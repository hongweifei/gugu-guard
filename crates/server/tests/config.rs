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
///
/// `fs_writable` 控制文件管理的写权限，与设置页的保存权限是两件事；
/// `api_key` 决定对外监听时面板是否可写。
fn build_with(path: &std::path::Path, fs_writable: bool, api_key: Option<&str>) -> Router {
    let config = AppConfig::load(path).expect("读配置");
    let shared = gugu_core::manager::start(&config, Some(path.to_path_buf()));
    let state = AppState::new(shared)
        .with_config(Some(path.to_path_buf()), &config)
        .with_api_key(api_key.map(str::to_string))
        .with_fs(Vec::new(), fs_writable);
    gugu_server::api::routes().with_state(state)
}

fn build(path: &std::path::Path) -> Router {
    build_with(path, true, None)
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

/// 对外监听的最小配置：没有 `api_key`，面板一律只读。
const PUBLIC_SEED: &str =
    "[daemon]\nnode_name = \"对外机\"\n\n[daemon.web]\naddr = \"0.0.0.0\"\nport = 19090\n";

/// 回环监听但关掉了设置页写开关。
const CONFIG_OFF_SEED: &str = "[daemon]\nnode_name = \"测试机\"\n\n[daemon.web]\naddr = \"127.0.0.1\"\nport = 19090\nconfig_write = false\n";

fn seed_text(dir: &common::TempDir, text: &str) -> std::path::PathBuf {
    let path = dir.path().join("gugu.toml");
    std::fs::write(&path, text).expect("写初稿");
    path
}

#[tokio::test]
async fn reads_the_declared_config_and_raw_text() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(build(&path), "GET", "/api/v1/config", None).await;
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
    let app = build(&path);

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
        build(&path),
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

/// 文件管理的只读开关与设置页无关：关掉 `fs_write` 仍然能改配置。
#[tokio::test]
async fn file_scope_read_only_does_not_block_config_saving() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(
        build_with(&path, false, None),
        "PUT",
        "/api/v1/config",
        Some(json!({ "daemon": { "node_name": "只读文件也能改配置" }, "nodes": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(std::fs::read_to_string(&path)
        .expect("读回")
        .contains("只读文件也能改配置"));
}

/// `daemon.web.config_write = false` 时面板只读，原因指向这个开关。
#[tokio::test]
async fn config_write_switch_off_keeps_the_panel_read_only() {
    let dir = tempdir();
    let path = seed_text(&dir, CONFIG_OFF_SEED);

    let (status, view) = call(build(&path), "GET", "/api/v1/config", None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["writable"], false, "{view}");
    assert!(
        view["readonly_reason"]
            .as_str()
            .expect("只读原因")
            .contains("config_write"),
        "{view}"
    );

    let (status, body) = call(
        build(&path),
        "PUT",
        "/api/v1/config",
        Some(json!({ "daemon": {}, "nodes": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(std::fs::read_to_string(&path)
        .expect("读回")
        .contains("测试机"));
}

/// 对外监听又没有 API Key：任何能访问面板的人都能改守护进程配置，因此只读。
#[tokio::test]
async fn public_bind_without_api_key_keeps_the_panel_read_only() {
    let dir = tempdir();
    let path = seed_text(&dir, PUBLIC_SEED);

    let (_, view) = call(build(&path), "GET", "/api/v1/config", None).await;
    assert_eq!(view["writable"], false, "{view}");
    assert!(
        view["readonly_reason"]
            .as_str()
            .expect("只读原因")
            .contains("api_key"),
        "{view}"
    );

    let (status, body) = call(
        build(&path),
        "PUT",
        "/api/v1/config/raw",
        Some(json!({ "raw": "[daemon]\nnode_name = \"匿名改\"\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), PUBLIC_SEED);
}

/// 配了 API Key 之后，对外监听同样可以保存。
#[tokio::test]
async fn public_bind_with_api_key_allows_saving() {
    let dir = tempdir();
    let path = seed_text(&dir, PUBLIC_SEED);

    let app = build_with(&path, true, Some("hub-secret"));
    let (_, view) = call(app.clone(), "GET", "/api/v1/config", None).await;
    assert_eq!(view["writable"], true, "{view}");
    assert_eq!(view["readonly_reason"], Value::Null, "{view}");

    let (status, body) = call(
        app,
        "PUT",
        "/api/v1/config",
        Some(json!({ "daemon": { "node_name": "带钥匙改" }, "nodes": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(std::fs::read_to_string(&path)
        .expect("读回")
        .contains("带钥匙改"));
}

#[tokio::test]
async fn raw_text_is_written_verbatim_and_backed_up() {
    let dir = tempdir();
    let path = seed(&dir);
    let app = build(&path);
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
        build(&path),
        "PUT",
        "/api/v1/config/raw",
        Some(json!({ "raw": "[daemon\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), SEED);
}

/// 能解析但起不来的配置同样不能写盘：原实现先写、再校验、再拒绝，
/// 磁盘上留下了一份重启就会失败的配置。
#[tokio::test]
async fn raw_text_that_cannot_start_leaves_the_file_untouched() {
    let dir = tempdir();
    let path = seed(&dir);
    let broken = concat!(
        "[daemon]\nnode_name = \"测试机\"\n\n",
        "[daemon.web]\naddr = \"127.0.0.1\"\nport = 19090\n\n",
        "[processes.bad]\ncommand = \"  \"\n",
    );

    let (status, body) = call(
        build(&path),
        "PUT",
        "/api/v1/config/raw",
        Some(json!({ "raw": broken })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("command"),
        "{body}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("读回"),
        SEED,
        "被拒绝的配置不得覆盖原文件"
    );
}

#[tokio::test]
async fn unreadable_config_reports_a_problem_not_an_empty_editor() {
    let dir = tempdir();
    // 路径是目录：`exists()` 为真，但读取原文必然失败，跨平台可复现。
    let path = dir.path().join("config-as-directory");
    std::fs::create_dir_all(&path).expect("建目录");

    let config = AppConfig::default();
    let shared = gugu_core::manager::start(&config, Some(path.clone()));
    let state = AppState::new(shared).with_config(Some(path.clone()), &config);
    let app = gugu_server::api::routes().with_state(state);

    let (status, view) = call(app, "GET", "/api/v1/config", None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["exists"], true, "{view}");
    assert_eq!(view["raw"], "", "{view}");
    let problems = view["problems"].as_array().expect("问题清单");
    assert!(
        problems.iter().any(|item| item
            .as_str()
            .unwrap_or_default()
            .contains("读取配置文件原文失败")),
        "读取失败必须出现在 problems 里，否则用户会把空编辑器当成空配置：{view}"
    );
}

/// 未知键只是告警（启动也照常运行），不能把设置页的保存永久锁死。
#[tokio::test]
async fn unknown_keys_do_not_block_saving() {
    let dir = tempdir();
    let path = seed_text(
        &dir,
        "[daemon]\nnode_name = \"测试机\"\n\n[daemon.web]\naddr = \"127.0.0.1\"\nport = 19090\nprot = 19091\n",
    );

    let (status, body) = call(
        build(&path),
        "PUT",
        "/api/v1/config",
        Some(json!({ "daemon": { "node_name": "清理未知键" }, "nodes": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = std::fs::read_to_string(&path).expect("读回");
    assert!(saved.contains("清理未知键"), "{saved}");
    assert!(
        !saved.contains("prot ="),
        "结构化保存应移除拼错的键：\n{saved}"
    );
}

#[tokio::test]
async fn validate_reports_problems_without_writing() {
    let dir = tempdir();
    let path = seed(&dir);

    let (status, body) = call(
        build(&path),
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
