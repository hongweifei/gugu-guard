//! Web 服务器（nginx / OpenResty / Caddy）管理接口：实例、站点、校验、重载与配置读写。
//!
//! 实例来自 `daemon.webstack`，没有登记时按常见安装位置自动发现，因此列表接口本身
//! 是只读的。重载与写配置受 `daemon.webstack.write` 控制，只读时返回 403；
//! 写入后校验不过返回 422，正文带工具输出（此时文件已回滚）。
//!
//! 执行外部命令会阻塞，全部放到阻塞线程池，避免占住运行时。

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use gugu_core::error::GuguError;
use gugu_core::webstack::WebStack;
use serde::{Deserialize, Serialize};

use super::types::ApiError;
use crate::state::AppState;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/webstack", get(list_webstack))
        .route("/api/v1/webstack/{name}", get(detail_webstack))
        .route("/api/v1/webstack/{name}/sites", get(sites_webstack))
        .route("/api/v1/webstack/{name}/test", post(test_webstack))
        .route("/api/v1/webstack/{name}/reload", post(reload_webstack))
        .route(
            "/api/v1/webstack/{name}/config",
            get(read_config).put(save_config),
        )
}

/// 列表响应：实例 + 是否可写 + 配置项本身的问题。
#[derive(Debug, Serialize)]
struct WebStackList {
    write: bool,
    instances: Vec<gugu_core::webstack::InstanceView>,
    problems: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ConfigQuery {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ConfigBody {
    content: String,
    #[serde(default)]
    path: Option<String>,
}

async fn list_webstack(State(state): State<AppState>) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, |stack| Ok(stack.list())).await {
        Ok(instances) => Json(WebStackList {
            write: state.webstack.write(),
            problems: state.webstack.problems().to_vec(),
            instances,
        })
        .into_response(),
        Err(error) => failure(error),
    }
}

async fn detail_webstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, move |stack| stack.detail(&name)).await {
        Ok(detail) => Json(detail).into_response(),
        Err(error) => failure(error),
    }
}

async fn sites_webstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, move |stack| stack.sites(&name)).await {
        Ok(parsed) => Json(parsed).into_response(),
        Err(error) => failure(error),
    }
}

async fn test_webstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, move |stack| stack.test(&name)).await {
        Ok(report) => Json(report).into_response(),
        Err(error) => failure(error),
    }
}

async fn reload_webstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, move |stack| stack.reload(&name)).await {
        Ok(report) => Json(report).into_response(),
        Err(error) => failure(error),
    }
}

async fn read_config(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<ConfigQuery>,
) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, move |stack| stack.read(&name, query.path.as_deref())).await {
        Ok(file) => Json(file).into_response(),
        Err(error) => failure(error),
    }
}

async fn save_config(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<ConfigBody>,
) -> Response {
    let stack = Arc::clone(&state.webstack);
    match blocking(stack, move |stack| {
        stack.save(&name, body.path.as_deref(), &body.content)
    })
    .await
    {
        Ok(saved) => Json(saved).into_response(),
        Err(error) => failure(error),
    }
}

/// 把同步的探测与命令执行移到阻塞线程池。
async fn blocking<T, F>(stack: Arc<WebStack>, job: F) -> gugu_core::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&WebStack) -> gugu_core::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || job(&stack))
        .await
        .map_err(|error| GuguError::WebFailed(format!("Web 服务器操作被中断: {error}")))?
}

/// 启动门槛：打开写开关、监听非回环地址、又没有 API Key 时拒绝启动。
///
/// # Errors
/// 返回人类可读的拒绝原因。
pub fn check_exposure(
    addr: std::net::IpAddr,
    api_key: Option<&str>,
    writable: bool,
) -> Result<(), String> {
    let has_key = api_key.is_some_and(|key| !key.trim().is_empty());
    if !writable || addr.is_loopback() || has_key {
        return Ok(());
    }
    Err(format!(
        "已开启 Web 服务器管理写权限（daemon.webstack.write = true），但监听地址 {addr} 不是回环地址且未配置 API Key。\
         写权限等于让能访问面板的人修改 nginx / Caddy 的配置并触发热载：请配置 daemon.api_key（或 GUGU_API_KEY），\
         或只监听 127.0.0.1，或把 daemon.webstack.write 设为 false。"
    ))
}

/// 统一的错误出口：状态码按错误类别给，正文保持一句话。
fn failure(error: GuguError) -> Response {
    let status = match &error {
        GuguError::WebReadOnly | GuguError::WebPathDenied(_) => StatusCode::FORBIDDEN,
        GuguError::NotFound(_) => StatusCode::NOT_FOUND,
        GuguError::InvalidPath(_) => StatusCode::BAD_REQUEST,
        GuguError::ConfigInvalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(ApiError::new(error.to_string()))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_distinct_status_codes() {
        assert_eq!(
            failure(GuguError::WebReadOnly).status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            failure(GuguError::WebPathDenied("x".into())).status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            failure(GuguError::NotFound("x".into())).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            failure(GuguError::InvalidPath("x".into())).status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            failure(GuguError::ConfigInvalid("x".into())).status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            failure(GuguError::WebFailed("x".into())).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn public_writable_binds_need_a_key() {
        let public: std::net::IpAddr = "0.0.0.0".parse().expect("通配地址");
        assert!(check_exposure(public, None, false).is_ok());
        assert!(check_exposure(public, Some("secret"), true).is_ok());
        let error = check_exposure(public, None, true).expect_err("应拒绝");
        assert!(error.contains("webstack.write"), "{error}");
        let loopback: std::net::IpAddr = "127.0.0.1".parse().expect("回环地址");
        assert!(check_exposure(loopback, None, true).is_ok());
    }
}
