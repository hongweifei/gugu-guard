// 接口测试的共享装配：默认配置、路由、认证与请求发送。
//
// 域文件以 `use super::support::*` 拿到这里的全部辅助。

pub(crate) use axum::body::Body;
pub(crate) use axum::http::{Request, StatusCode};
pub(crate) use axum::middleware;
pub(crate) use gugu_core::config::AppConfig;
pub(crate) use gugu_core::manager::SharedManager;
pub(crate) use gugu_server::state::AppState;
pub(crate) use tower::ServiceExt;

// ── 测试辅助 ──────────────────────────────────────────────

pub(crate) use crate::common::tempdir;

pub(crate) fn make_app() -> axum::Router {
    make_app_with_key(None)
}

pub(crate) fn make_app_with_key(api_key: Option<String>) -> axum::Router {
    let config = AppConfig::default();
    let shared = gugu_core::manager::start(&config, None);
    build_router(shared, api_key)
}

pub(crate) fn make_app_with_dir(dir: &std::path::Path) -> axum::Router {
    make_app_with_dir_and_key(dir, None)
}

pub(crate) fn make_app_with_dir_and_key(
    dir: &std::path::Path,
    api_key: Option<String>,
) -> axum::Router {
    let config = AppConfig::default();
    let config_path = dir.join("gugu.toml");
    let shared = gugu_core::manager::start(&config, Some(config_path));
    build_router(shared, api_key)
}

pub(crate) fn spawn_app_with_shared(dir: &std::path::Path) -> (axum::Router, SharedManager) {
    let config = AppConfig::default();
    let config_path = dir.join("gugu.toml");
    let shared = gugu_core::manager::start(&config, Some(config_path));
    let app = build_router(shared.clone(), None);
    (app, shared)
}

pub(crate) fn build_router(shared: SharedManager, api_key: Option<String>) -> axum::Router {
    build_router_with_shutdown(shared, api_key, None)
}

pub(crate) fn build_router_with_shutdown(
    shared: SharedManager,
    api_key: Option<String>,
    shutdown_tx: Option<tokio::sync::mpsc::Sender<()>>,
) -> axum::Router {
    build_router_with_roots(shared, api_key, shutdown_tx, Vec::new())
}

pub(crate) fn build_router_with_roots(
    shared: SharedManager,
    api_key: Option<String>,
    shutdown_tx: Option<tokio::sync::mpsc::Sender<()>>,
    fs_roots: Vec<std::path::PathBuf>,
) -> axum::Router {
    build_router_with_fs(shared, api_key, shutdown_tx, fs_roots, false)
}

pub(crate) fn build_router_with_fs(
    shared: SharedManager,
    api_key: Option<String>,
    shutdown_tx: Option<tokio::sync::mpsc::Sender<()>>,
    fs_roots: Vec<std::path::PathBuf>,
    fs_write: bool,
) -> axum::Router {
    build_router_with_fs_and_limit(shared, api_key, shutdown_tx, fs_roots, fs_write, 0)
}

pub(crate) fn build_router_with_fs_and_limit(
    shared: SharedManager,
    api_key: Option<String>,
    shutdown_tx: Option<tokio::sync::mpsc::Sender<()>>,
    fs_roots: Vec<std::path::PathBuf>,
    fs_write: bool,
    limit_bytes: u64,
) -> axum::Router {
    let state = AppState::new(shared)
        .with_api_key(api_key)
        .with_shutdown(shutdown_tx)
        .with_fs(fs_roots, fs_write)
        .with_upload_limit(limit_bytes);
    let cors_layer = tower_http::cors::CorsLayer::permissive();

    let protected = gugu_server::api::routes()
        .merge(gugu_server::ws::routes())
        .merge(gugu_server::metrics::routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            gugu_server::api::auth_middleware,
        ));

    axum::Router::new()
        .merge(protected)
        .layer(cors_layer)
        .with_state(state)
}

pub(crate) fn create_process_body(command: &str, start_now: bool) -> serde_json::Value {
    create_process_body_with_group(command, start_now, None)
}

pub(crate) fn create_process_body_with_group(
    command: &str,
    start_now: bool,
    group: Option<&str>,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "command": command,
        "auto_start": false,
        "start_now": start_now,
    });
    if let Some(g) = group {
        body["group"] = serde_json::Value::String(g.to_string());
    }
    body
}

pub(crate) async fn send_get(app: axum::Router, uri: &str) -> axum::http::Response<Body> {
    app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

pub(crate) async fn send_post(app: axum::Router, uri: &str) -> axum::http::Response<Body> {
    app.oneshot(
        Request::builder()
            .method("POST")
            .uri(uri)
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap()
}

pub(crate) async fn send_delete(app: axum::Router, uri: &str) -> axum::http::Response<Body> {
    app.oneshot(
        Request::builder()
            .method("DELETE")
            .uri(uri)
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap()
}

pub(crate) async fn create_process(
    app: axum::Router,
    name: &str,
    command: &str,
    start_now: bool,
) -> axum::http::Response<Body> {
    let body = create_process_body(command, start_now);
    app.oneshot(
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/processes/{name}"))
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_string(&body).unwrap()))
            .unwrap(),
    )
    .await
    .unwrap()
}
