//! 配置管理端点的集成测试：读取、结构化保存、原文保存与校验拦截。

mod common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use common::tempdir;
use gugu_core::config::AppConfig;
use gugu_server::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

/// 与生产同构的路由：设置页只用到 REST 层，认证与审计在别的测试里覆盖。
fn build(path: &std::path::Path, writable: bool) -> Router {
    let config = AppConfig::load(path).expect("读配置");
    let shared = gugu_core::manager::start(&config, Some(path.to_path_buf()));
    let state = AppState::new(shared)
        .with_config(Some(path.to_path_buf()), &config)
        .with_fs(Vec::new(), writable);
    gugu_server::api::routes().with_state(state)
}

async fn call(app: Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .oneshot(builder.body(payload).expect("构造请求失败"))
        .await
        .expect("请求处理失败");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 256 * 1024)
        .await
        .expect("读取响应体失败");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

const SEED: &str = "[daemon]\nnode_name = \"测试机\"\n\n[daemon.web]\naddr = \"127.0.0.1\"\nport = 19090\n\n[processes.demo]\ncommand = \"ping\"\nargs = [\"-n\", \"1\", \"127.0.0.1\"]\nauto_start = false\n";

fn seed(dir: &common::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("gugu.toml");
    std::fs::write(&path, SEED).expect("写初稿");
    path
}

#[tokio::test]
async fn reads_the_declared_config_and_raw_text() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(build(&path, true), "GET", "/api/v1/config", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["path"].as_str(),
        Some(path.display().to_string().as_str())
    );
    assert_eq!(body["config"]["daemon"]["node_name"], "测试机");
    assert_eq!(body["config"]["daemon"]["web"]["port"], 19090);
    assert!(body["raw"].as_str().expect("原文").contains("测试机"));
    assert!(body["problems"].as_array().expect("问题清单").is_empty());
    assert!(body["restart"].as_array().expect("重启清单").is_empty());
    assert_eq!(body["writable"], true);
}

#[tokio::test]
async fn saving_settings_keeps_the_process_table() {
    let dir = tempdir();
    let path = seed(&dir);
    let app = build(&path, true);

    let (status, body) = call(
        app.clone(),
        "PUT",
        "/api/v1/config",
        Some(json!({
            "daemon": { "node_name": "改后", "web": { "addr": "127.0.0.1", "port": 9191 } },
            "nodes": []
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reloaded"], true, "{body}");

    let text = std::fs::read_to_string(&path).expect("读回");
    assert!(text.contains("node_name = \"改后\""), "{text}");
    assert!(text.contains("port = 9191"), "{text}");
    assert!(text.contains("[processes.demo]"), "进程表应保留：{text}");

    let (_, view) = call(app, "GET", "/api/v1/config", None).await;
    let restarts = view["restart"].as_array().expect("重启清单");
    assert!(
        restarts.iter().any(|item| item["scope"] == "daemon.web"),
        "端口改动应要求重启：{restarts:?}"
    );
}

#[tokio::test]
async fn invalid_settings_are_rejected_before_writing() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(
        build(&path, true),
        "PUT",
        "/api/v1/config",
        Some(json!({
            "daemon": { "agent": { "enabled": true, "agents": [] } },
            "nodes": []
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .expect("错误文案")
            .contains("没有定义任何 agent"),
        "{body}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), SEED);
}

#[tokio::test]
async fn readonly_scope_refuses_to_save() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(
        build(&path, false),
        "PUT",
        "/api/v1/config",
        Some(json!({ "daemon": {}, "nodes": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), SEED);
}

#[tokio::test]
async fn raw_text_is_written_verbatim_and_backed_up() {
    let dir = tempdir();
    let path = seed(&dir);
    let app = build(&path, true);
    let raw = "# 手写说明\n[daemon]\nnode_name = \"原文\"\n";

    let (status, body) = call(
        app.clone(),
        "PUT",
        "/api/v1/config/raw",
        Some(json!({ "raw": raw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), raw);
    let backup = std::fs::read_to_string(dir.path().join("gugu.toml.bak")).expect("应有备份");
    assert!(backup.contains("测试机"), "{backup}");
}

#[tokio::test]
async fn broken_raw_text_leaves_the_file_untouched() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(
        build(&path, true),
        "PUT",
        "/api/v1/config/raw",
        Some(json!({ "raw": "[daemon\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), SEED);
}

#[tokio::test]
async fn validate_reports_problems_without_writing() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(
        build(&path, true),
        "POST",
        "/api/v1/config/validate",
        Some(json!({ "raw": "[daemon]\nnode_name = 1\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let problems = body["problems"].as_array().expect("问题清单");
    assert!(
        problems
            .iter()
            .any(|item| item.as_str().unwrap_or_default().contains("解析配置失败")),
        "{problems:?}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), SEED);
}
