//! 数据库实例接口：实例清单、详情、配置巡检与配置读取。
//!
//! 实例来自 `daemon.dbstack`，没有登记时按常见安装位置自动发现，因此列表接口本身
//! 是只读的。巡检只读配置与文件头，不连库、不执行 SQL；配置读取对口令做遮盖，
//! 浏览器拿不到 `requirepass` 这类值。
//!
//! 巡检要读盘并可能调用客户端命令行，全部放到阻塞线程池，避免占住运行时。

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use gugu_core::dbstack::DbStack;
use gugu_core::error::GuguError;
use serde::{Deserialize, Serialize};

use super::error::ok;
use super::failure;
use crate::state::AppState;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/dbstack", get(list_dbstack))
        .route("/api/v1/dbstack/{name}", get(detail_dbstack))
        .route("/api/v1/dbstack/{name}/check", post(check_dbstack))
        .route("/api/v1/dbstack/{name}/config", get(read_config))
        .route("/api/v1/dbstack/{name}/query", post(query_dbstack))
        .route(
            "/api/v1/dbstack/{name}/backups",
            get(list_backups).post(create_backup),
        )
        .route(
            "/api/v1/dbstack/{name}/backups/{file}",
            axum::routing::delete(delete_backup),
        )
        .route("/api/v1/dbstack/{name}/restore", post(restore_backup))
}

/// 列表响应：实例 + 是否可写 + 配置项本身的问题。
#[derive(Debug, Serialize)]
struct DbStackList {
    write: bool,
    instances: Vec<gugu_core::dbstack::InstanceView>,
    problems: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ConfigQuery {
    #[serde(default)]
    path: Option<String>,
}

/// 恢复请求：`file` 是备份目录里的文件名。
#[derive(Debug, Deserialize)]
struct RestoreBody {
    file: String,
}

#[derive(Debug, Serialize)]
struct BackupsResponse {
    /// 备份落盘目录，方便运维直接去取文件。
    dir: String,
    keep: usize,
    backups: Vec<gugu_core::dbstack::BackupFile>,
}

async fn list_dbstack(State(state): State<AppState>) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, |stack| Ok(stack.list())).await {
        Ok(instances) => Json(DbStackList {
            write: state.dbstack.write(),
            problems: state.dbstack.problems().to_vec(),
            instances,
        })
        .into_response(),
        Err(error) => failure(error),
    }
}

async fn detail_dbstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, move |stack| stack.detail(&name)).await {
        Ok(detail) => Json(detail).into_response(),
        Err(error) => failure(error),
    }
}

async fn check_dbstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, move |stack| stack.check(&name)).await {
        Ok(report) => Json(report).into_response(),
        Err(error) => failure(error),
    }
}

async fn read_config(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<ConfigQuery>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, move |stack| {
        stack.read_config(&name, query.path.as_deref())
    })
    .await
    {
        Ok(file) => Json(file).into_response(),
        Err(error) => failure(error),
    }
}

async fn query_dbstack(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(request): Json<gugu_core::dbstack::QueryRequest>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, move |stack| stack.query(&name, &request)).await {
        Ok(result) => Json(result).into_response(),
        Err(error) => failure(error),
    }
}

async fn list_backups(State(state): State<AppState>, AxumPath(name): AxumPath<String>) -> Response {
    let stack = Arc::clone(&state.dbstack);
    let dir = gugu_core::config::path_to_forward_slashes(state.dbstack.backup_dir());
    match blocking(stack, move |stack| stack.backups(&name)).await {
        Ok(backups) => Json(BackupsResponse {
            dir,
            keep: state.dbstack.keep(),
            backups,
        })
        .into_response(),
        Err(error) => failure(error),
    }
}

async fn create_backup(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, move |stack| stack.backup(&name)).await {
        Ok(outcome) => Json(outcome).into_response(),
        Err(error) => failure(error),
    }
}

async fn restore_backup(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<RestoreBody>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    match blocking(stack, move |stack| stack.restore(&name, &body.file)).await {
        Ok(message) => ok(&message),
        Err(error) => failure(error),
    }
}

async fn delete_backup(
    State(state): State<AppState>,
    AxumPath((name, file)): AxumPath<(String, String)>,
) -> Response {
    let stack = Arc::clone(&state.dbstack);
    let removed = file.clone();
    match blocking(stack, move |stack| stack.remove_backup(&name, &file)).await {
        Ok(()) => ok(format!("已删除备份 {removed}")),
        Err(error) => failure(error),
    }
}

/// 把同步的探测、读盘与导出移到阻塞线程池。
async fn blocking<T, F>(stack: Arc<DbStack>, job: F) -> gugu_core::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&DbStack) -> gugu_core::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || job(&stack))
        .await
        .map_err(|error| GuguError::DbFailed(format!("数据库操作被中断: {error}")))?
}
