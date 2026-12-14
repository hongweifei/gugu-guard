//! 重启端点的集成测试：写门槛、配置预检、信号送达与未接线时的回退。

mod common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use common::tempdir;
use gugu_core::config::AppConfig;
use gugu_server::state::AppState;
use serde_json::Value;
use tokio::sync::mpsc;
use tower::ServiceExt;

const SEED: &str =
    "[daemon]\nnode_name = \"测试机\"\n\n[daemon.web]\naddr = \"127.0.0.1\"\nport = 19090\n";

/// 与生产同构的路由；返回重启信号的接收端，用来断言「有没有真的发出去」。
fn build(path: &std::path::Path) -> (Router, mpsc::Receiver<()>) {
    let config = AppConfig::load(path).expect("读配置");
    let shared = gugu_core::manager::start(&config, Some(path.to_path_buf()));
    let (tx, rx) = mpsc::channel(1);
    let state = AppState::new(shared)
        .with_config(Some(path.to_path_buf()), &config)
        .with_restart(Some(tx));
    (gugu_server::api::routes().with_state(state), rx)
}

fn build_without_channel(path: &std::path::Path) -> Router {
    let config = AppConfig::load(path).expect("读配置");
    let shared = gugu_core::manager::start(&config, Some(path.to_path_buf()));
    let state = AppState::new(shared).with_config(Some(path.to_path_buf()), &config);
    gugu_server::api::routes().with_state(state)
}

async fn post_restart(app: Router) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/restart")
        .body(Body::empty())
        .expect("构造请求失败");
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

fn seed(dir: &common::TempDir, text: &str) -> std::path::PathBuf {
    let path = dir.path().join("gugu.toml");
    std::fs::write(&path, text).expect("写初稿");
    path
}

#[tokio::test]
async fn restart_is_accepted_and_signals_the_daemon() {
    let dir = tempdir();
    let path = seed(&dir, SEED);
    let (app, mut rx) = build(&path);

    let (status, body) = post_restart(app).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(body["message"].as_str().expect("提示文案").contains("重启"));
    assert!(rx.try_recv().is_ok(), "应把重启请求发给守护进程");
}

#[tokio::test]
async fn restart_follows_the_config_write_gate() {
    let dir = tempdir();
    let path = seed(&dir, &format!("{SEED}\nconfig_write = false\n"));
    let (app, mut rx) = build(&path);

    let (status, body) = post_restart(app).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body["error"]
        .as_str()
        .expect("错误文案")
        .contains("config_write"));
    assert!(rx.try_recv().is_err(), "被拒的请求不该发出信号");
}

#[tokio::test]
async fn restart_refuses_a_config_it_cannot_parse() {
    let dir = tempdir();
    let path = seed(&dir, SEED);
    let (app, mut rx) = build(&path);
    // 构造完运行态之后再写坏文件：模拟「面板外手改坏了配置，然后点重启」。
    std::fs::write(&path, "[daemon\n").expect("写坏配置");

    let (status, body) = post_restart(app).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]
        .as_str()
        .expect("错误文案")
        .contains("无法解析"));
    assert!(rx.try_recv().is_err(), "坏配置不该发出重启信号");
}

#[tokio::test]
async fn restart_refuses_a_config_that_cannot_start() {
    let dir = tempdir();
    let path = seed(
        &dir,
        &format!("{SEED}\n[processes.bad]\ncommand = \"  \"\n"),
    );
    let (app, mut rx) = build(&path);

    let (status, body) = post_restart(app).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().expect("错误文案").contains("起不来"));
    assert!(rx.try_recv().is_err(), "起不来的配置不该发出重启信号");
}

/// 未知键只是被忽略，启动与重启都照常；不能因为它让服务永远重启不了。
#[tokio::test]
async fn restart_ignores_unknown_keys() {
    let dir = tempdir();
    let path = seed(&dir, &format!("{SEED}prot = 19091\n"));
    let (app, mut rx) = build(&path);

    let (status, body) = post_restart(app).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(rx.try_recv().is_ok(), "未知键不该阻止重启");
}

#[tokio::test]
async fn restart_reports_when_no_channel_is_wired() {
    let dir = tempdir();
    let path = seed(&dir, SEED);

    let (status, body) = post_restart(build_without_channel(&path)).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
    assert!(body["error"]
        .as_str()
        .expect("错误文案")
        .contains("重启通道"));
}
