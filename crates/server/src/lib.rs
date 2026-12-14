//! 服务端库：HTTP/WebSocket 服务、静态资源与各业务模块。
//!
//! 入口只做装配：端口绑定在 [`bind`]，启动门槛在 [`exposure`]，
//! 业务按资源分布在 [`api`]、[`terminal`]、[`nodes`]、[`ws`] 等模块。

pub mod agent;
pub mod api;
pub mod assets;
pub mod audit;
mod bind;
pub mod exposure;
pub mod metrics;
pub mod nodes;
mod peer;
pub mod state;
pub mod terminal;
pub mod uploads;
pub mod ws;

use std::net::SocketAddr;

use axum::http::HeaderValue;
use axum::middleware;
use axum::Router;
use state::AppState;
use tower_http::cors::CorsLayer;

use exposure::Surface;

/// 启动 HTTP/WebSocket 服务器。
///
/// # Errors
/// 端口绑定失败、服务器运行异常，或启动门槛不通过时返回错误。
pub async fn run_server(
    addr: SocketAddr,
    state: AppState,
    mut shutdown_rx: tokio::sync::oneshot::Receiver<()>,
) -> anyhow::Result<()> {
    // 库调用方也不能绕过这条门槛：终端、文件写、Web 服务器写、数据库写四者条件一致。
    let api_key = state.api_key.as_deref();
    for (enabled, surface) in [
        (state.terminal_enabled, Surface::Terminal),
        (state.fs.writable(), Surface::FsWrite),
        (state.webstack.write(), Surface::WebstackWrite),
        (state.dbstack.write(), Surface::DbstackWrite),
        (
            state.agent.enabled() && state.agent.settings().terminal,
            Surface::AgentTerminal,
        ),
    ] {
        exposure::check(addr.ip(), api_key, enabled, surface).map_err(anyhow::Error::msg)?;
    }

    let poller_target = std::sync::Arc::clone(&state.nodes);
    let auto_state = state.clone();

    let cors_layer = if state.cors_origins.is_empty() {
        CorsLayer::permissive()
    } else {
        // 逐条解析后交给 CorsLayer：解析失败直接拒绝启动。旧做法会静默丢弃坏来源，
        // 全部丢弃时跨域请求悄悄失效，用户只能看到浏览器拒绝而没有服务端线索。
        let mut origins: Vec<HeaderValue> = Vec::with_capacity(state.cors_origins.len());
        for origin in &state.cors_origins {
            let value = HeaderValue::from_str(origin).map_err(|_| {
                anyhow::anyhow!("daemon.web.cors_origins 里的 {origin:?} 不是合法的 HTTP 来源")
            })?;
            origins.push(value);
        }
        CorsLayer::new()
            .allow_origin(origins)
            .allow_methods(tower_http::cors::Any)
            .allow_headers(tower_http::cors::Any)
    };

    // 审计层在最外层：认证失败的请求也会被记下来。
    let protected = api::routes()
        .merge(ws::routes())
        .merge(metrics::routes())
        .merge(terminal::routes())
        .merge(nodes::routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            api::auth_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            audit::audit_middleware,
        ));

    let app = Router::new()
        .merge(protected)
        .layer(cors_layer)
        .fallback(|req| std::future::ready(assets::serve(&req)))
        .with_state(state);

    let listener = bind::with_retry(addr).await?;
    tracing::info!("Web 服务已启动: http://{addr}");

    // 探测任务在端口绑定成功之后才起：绑定失败会直接返回，不留一个游离任务。
    // 没有从节点时任务立即结束。
    let poller = poller_target.spawn_poller();
    let cert_auto = api::spawn_cert_auto(auto_state);

    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = (&mut shutdown_rx).await;
    })
    .await;
    poller.abort();
    cert_auto.abort();
    served?;

    Ok(())
}
