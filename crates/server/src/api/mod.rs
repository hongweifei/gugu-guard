//! REST API：路由注册与共享辅助。子模块按资源划分 handler，
//! 类型集中在 [`types`]，认证在 [`auth`]，错误出口在 [`error`]；
//! 对外仅暴露 [`routes`] 与 [`auth_middleware`]。

mod agent;
mod audit;
mod auth;
mod cert;
mod config;
mod daemon;
mod dbstack;
mod error;
pub mod fs;
mod groups;
mod history;
mod logs;
mod processes;
mod stats;
mod types;
mod update;
pub mod webstack;

use axum::{
    routing::{get, post, put},
    Router,
};

use crate::state::AppState;

pub use auth::auth_middleware;
pub(crate) use cert::spawn_auto as spawn_cert_auto;
pub(crate) use error::{failure, finish};

// ── 路由注册 ──────────────────────────────────────────────

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/processes", get(processes::list_processes))
        .route(
            "/api/v1/processes/{name}",
            get(processes::get_process)
                .post(processes::create_process)
                .put(processes::update_process)
                .delete(processes::delete_process),
        )
        .route(
            "/api/v1/processes/{name}/config",
            get(processes::get_process_config),
        )
        .route(
            "/api/v1/processes/{name}/start",
            post(processes::start_process),
        )
        .route(
            "/api/v1/processes/{name}/stop",
            post(processes::stop_process),
        )
        .route(
            "/api/v1/processes/{name}/restart",
            post(processes::restart_process),
        )
        .route(
            "/api/v1/processes/{name}/logs",
            get(logs::get_logs).delete(logs::clear_logs),
        )
        .route(
            "/api/v1/processes/{name}/logs/search",
            get(logs::search_logs),
        )
        .route(
            "/api/v1/processes/{name}/logs/download",
            get(logs::download_logs),
        )
        .route(
            "/api/v1/processes/{name}/health",
            post(processes::check_health),
        )
        .route(
            "/api/v1/processes/{name}/history",
            get(history::process_history),
        )
        .route(
            "/api/v1/processes/{name}/exits",
            get(history::process_exits),
        )
        .route("/api/v1/system", get(history::system_history))
        .route("/api/v1/stats", get(stats::get_stats))
        .route("/api/v1/groups", get(groups::list_groups))
        .route("/api/v1/groups/{group}", get(groups::get_group))
        .route("/api/v1/groups/{group}/start", post(groups::start_group))
        .route("/api/v1/groups/{group}/stop", post(groups::stop_group))
        .route(
            "/api/v1/groups/{group}/restart",
            post(groups::restart_group),
        )
        .route("/api/v1/reload", post(daemon::reload_config))
        .route("/api/v1/shutdown", post(daemon::shutdown))
        .route("/api/v1/restart", post(daemon::restart))
        .route("/api/v1/config", get(config::show).put(config::save))
        .route("/api/v1/config/raw", put(config::save_raw))
        .route("/api/v1/config/validate", post(config::check))
        .route("/api/v1/audit", get(audit::list_audit))
        .route("/api/v1/audit/actions", get(audit::list_actions))
        .merge(fs::routes())
        .merge(update::routes())
        .merge(webstack::routes())
        .merge(dbstack::routes())
        .merge(cert::routes())
        .merge(agent::routes())
}
