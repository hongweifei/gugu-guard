//! Web 服务器管理接口的集成测试：列表、未知实例、只读拒绝、越界拒绝与写入后回滚。
//!
//! 校验与重载要真的跑起 nginx / caddy，这里用一个「必然失败的可执行文件」代替，
//! 覆盖的是接口层的判定与回滚路径；命令本身的正确性由 core 的单测负责。

use std::path::{Path, PathBuf};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::middleware;
use gugu_core::config::AppConfig;
use gugu_core::webstack::{InstanceConfig, WebStackConfig};
use gugu_server::state::AppState;
use serde_json::Value;
use tower::ServiceExt;

// ── 测试辅助 ──────────────────────────────────────────────

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "gugu-webstack-test-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("创建测试临时目录失败");
    TempDir { path }
}

/// 一个接受任意参数、退出码非零的可执行文件：把「校验不通过」这条路径跑通。
#[cfg(windows)]
fn failing_binary() -> PathBuf {
    // `where.exe` 找不到目标就返回 1，正好当失败命令。
    PathBuf::from(r"C:\Windows\System32\where.exe")
}

#[cfg(not(windows))]
fn failing_binary() -> PathBuf {
    PathBuf::from("/bin/false")
}

fn build_app(write: bool, dir: &Path) -> axum::Router {
    let config = AppConfig::default();
    let shared = gugu_core::manager::start(&config, None);
    let webstack = WebStackConfig {
        write,
        instances: vec![InstanceConfig {
            name: "main".to_string(),
            kind: Some("nginx".to_string()),
            binary: Some(failing_binary()),
            config: Some(dir.join("nginx.conf")),
            admin: None,
        }],
    };
    let state = AppState::new(shared).with_webstack(&webstack);
    let protected = gugu_server::api::routes().layer(middleware::from_fn_with_state(
        state.clone(),
        gugu_server::api::auth_middleware,
    ));
    axum::Router::new().merge(protected).with_state(state)
}

async fn call(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(json) => {
            builder = builder.header("content-type", "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let request = builder.body(body).expect("构造请求失败");
    let response = app.oneshot(request).await.expect("请求处理失败");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("读取响应体失败");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn write_config(dir: &Path) -> PathBuf {
    let path = dir.join("nginx.conf");
    std::fs::write(
        &path,
        "http {\n    server {\n        listen 80;\n    }\n}\n",
    )
    .expect("写测试配置失败");
    path
}

// ── 用例 ──────────────────────────────────────────────────

#[tokio::test]
async fn the_list_reports_instances_and_the_write_switch() {
    let dir = tempdir();
    write_config(dir.path());
    let (status, body) = call(
        build_app(false, dir.path()),
        "GET",
        "/api/v1/webstack",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["write"], false);
    assert!(body["problems"].is_array());
    let names: Vec<&str> = body["instances"]
        .as_array()
        .expect("instances 是数组")
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    assert!(names.contains(&"main"), "{names:?}");

    let (status, body) = call(build_app(true, dir.path()), "GET", "/api/v1/webstack", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["write"], true);
}

#[tokio::test]
async fn an_unknown_instance_is_not_found() {
    let dir = tempdir();
    write_config(dir.path());
    let (status, body) = call(
        build_app(false, dir.path()),
        "GET",
        "/api/v1/webstack/nope",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].as_str().is_some_and(|text| !text.is_empty()));
}

#[tokio::test]
async fn writes_are_refused_when_the_switch_is_off() {
    let dir = tempdir();
    let config = write_config(dir.path());
    let app = build_app(false, dir.path());
    let (status, body) = call(
        app.clone(),
        "PUT",
        "/api/v1/webstack/main/config",
        Some(serde_json::json!({ "content": "http {}\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let message = body["error"].as_str().expect("错误正文");
    assert!(message.contains("webstack.write"), "{message}");

    let (status, _) = call(app, "POST", "/api/v1/webstack/main/reload", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 只读被拒之后文件必须原样不动。
    let after = std::fs::read_to_string(&config).expect("读配置");
    assert!(after.contains("listen 80"), "{after}");
}

#[tokio::test]
async fn reading_a_path_outside_the_config_dir_is_refused() {
    let dir = tempdir();
    write_config(dir.path());
    let (status, body) = call(
        build_app(true, dir.path()),
        "GET",
        "/api/v1/webstack/main/config?path=../../secret.txt",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body["error"].as_str().is_some_and(|text| !text.is_empty()));
}

#[tokio::test]
async fn a_failed_check_after_write_rolls_the_file_back() {
    let dir = tempdir();
    let config = write_config(dir.path());
    let original = std::fs::read_to_string(&config).expect("读原配置");
    let app = build_app(true, dir.path());

    let (status, body) = call(
        app,
        "PUT",
        "/api/v1/webstack/main/config",
        Some(serde_json::json!({ "content": "http {\n    broken\n}\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let message = body["error"].as_str().expect("错误正文");
    assert!(message.contains("回滚"), "{message}");

    let after = std::fs::read_to_string(&config).expect("读回配置");
    assert_eq!(after, original, "写入失败后应写回原内容");

    // 备份也要一并清掉，不能在目录里留垃圾。
    let leftovers: Vec<String> = std::fs::read_dir(dir.path())
        .expect("读目录")
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().contains(".gugu-bak-"))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}
