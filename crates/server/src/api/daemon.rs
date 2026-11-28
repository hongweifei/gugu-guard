//! 守护进程自身的控制端点：配置热重载与优雅停止。

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};

use crate::state::AppState;

use super::finish;
use super::types::{ApiError, ApiSuccess};

/// 重新读取配置文件并应用到运行中的进程表。
pub(super) async fn reload_config(State(state): State<AppState>) -> Response {
    let result = state.manager.reload_from_file().await;
    finish(result, "配置已重新加载")
}

/// 请求守护进程优雅停止（先停所有子进程，再退出）。
/// 响应先回给调用方，真正的退出由 CLI 侧的信号循环完成。
pub(super) async fn shutdown(State(state): State<AppState>) -> Response {
    match state.shutdown_tx.as_ref() {
        Some(tx) => {
            if tx.try_send(()).is_ok() {
                Json(ApiSuccess {
                    message: "守护进程正在优雅停止".to_string(),
                })
                .into_response()
            } else {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(ApiError::new("停止请求未能送达（通道已满或已关闭）")),
                )
                    .into_response()
            }
        }
        None => (
            StatusCode::NOT_IMPLEMENTED,
            Json(ApiError::new(
                "当前进程未启用 API 停止（请直接终止进程或停止服务）",
            )),
        )
            .into_response(),
    }
}
