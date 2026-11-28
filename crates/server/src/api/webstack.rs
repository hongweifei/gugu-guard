//! Web 服务器（nginx / OpenResty / Caddy）管理接口：实例、站点、校验、重载与配置读写。
//!
//! 实例来自 `daemon.webstack`，没有登记时按常见安装位置自动发现，因此列表接口本身
//! 是只读的。重载与写配置受 `daemon.webstack.write` 控制，只读时返回 403；
//! 写入后校验不过返回 422，正文带工具输出（此时文件已回滚）。
//!
//! 执行外部命令会阻塞，全部放到阻塞线程池，避免占住运行时。

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use gugu_core::error::GuguError;
use gugu_core::webstack::WebStack;
use serde::{Deserialize, Serialize};

use super::failure;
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
