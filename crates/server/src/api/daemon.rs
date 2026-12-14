//! 守护进程自身的控制端点：配置热重载、优雅停止与重启。

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use gugu_core::config::AppConfig;
use gugu_core::error::GuguError;

use crate::state::{AppState, NO_CONFIG};

use super::config::writable_guard;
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

/// 请求守护进程重启：先优雅停止，再由 CLI 侧拉起继任进程。
///
/// 与保存配置共用同一道写门槛——能改配置的人才能重启，面板才不会变成
/// 「谁都能让服务停一下」的入口。重启前再读一次磁盘配置，坏配置直接拒，
/// 免得停掉之后起不来。
pub(super) async fn restart(State(state): State<AppState>) -> Response {
    if let Some(blocked) = writable_guard(&state) {
        return blocked;
    }
    let Some(tx) = state.restart_tx.as_ref() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(ApiError::new(
                "当前进程没有可用的重启通道（常见于测试或嵌入式运行），请在面板外重启",
            )),
        )
            .into_response();
    };
    let Some(path) = state.config_path.as_ref() else {
        return super::failure(GuguError::Internal(NO_CONFIG.into()));
    };
    match AppConfig::load(path) {
        Ok(config) => {
            let problems = config.blocking_problems();
            if !problems.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiError::new(format!(
                        "磁盘上的配置有 {} 处问题，重启会起不来：{}",
                        problems.len(),
                        problems.join("；")
                    ))),
                )
                    .into_response();
            }
        }
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new(format!(
                    "磁盘上的配置无法解析，重启会起不来：{error}"
                ))),
            )
                .into_response();
        }
    }
    if tx.try_send(()).is_err() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError::new("重启请求未能送达（通道已满或已关闭）")),
        )
            .into_response();
    }
    (
        StatusCode::ACCEPTED,
        Json(ApiSuccess {
            message: "守护进程正在重启，面板会在就绪后自动恢复".to_string(),
        }),
    )
        .into_response()
}
