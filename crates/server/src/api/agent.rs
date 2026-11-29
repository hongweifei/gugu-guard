//! agent 接口：会话的增删查、提示、取消、续接与事件流，以及从节点的能力端点。
//!
//! 会话的创建与提示走 REST；事件流走 WebSocket，用来把 agent 的增量回复与
//! 工具调用推进面板。`/api/v1/agent/exec/*` 是同一份能力在从节点上的出口，
//! 由中心节点在会话作用于从节点时调用，因此也在同一套认证之内。

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use gugu_core::error::GuguError;
use serde::Deserialize;
use serde_json::json;

use super::failure;
use crate::agent::capability::{
    ExecBody, ExecResponse, ExitResponse, OkResponse, OutputBody, OutputResponse, ReadBody,
    ReadResponse, WaitBody, WriteBody,
};
use crate::agent::runtime::{CreateRequest, PromptResult, SessionDetail};
use crate::state::AppState;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/agent", get(overview))
        .route(
            "/api/v1/agent/sessions",
            get(list_sessions).post(create_session),
        )
        .route(
            "/api/v1/agent/sessions/{id}",
            get(session_detail).delete(remove_session),
        )
        .route("/api/v1/agent/sessions/{id}/prompt", post(prompt))
        .route("/api/v1/agent/sessions/{id}/cancel", post(cancel))
        .route("/api/v1/agent/sessions/{id}/close", post(close))
        .route("/api/v1/agent/sessions/{id}/resume", post(resume))
        .route("/api/v1/agent/sessions/{id}/events", get(events))
        .route("/api/v1/agent/exec/read", post(exec_read))
        .route("/api/v1/agent/exec/write", post(exec_write))
        .route("/api/v1/agent/exec/terminal", post(exec_terminal))
        .route("/api/v1/agent/exec/terminal/{id}/output", post(exec_output))
        .route("/api/v1/agent/exec/terminal/{id}/wait", post(exec_wait))
        .route("/api/v1/agent/exec/terminal/{id}/kill", post(exec_kill))
        .route(
            "/api/v1/agent/exec/terminal/{id}",
            axum::routing::delete(exec_release),
        )
}

/// 服务端错误到状态码的统一口径：会话不存在是 404，其余按请求不成立处理。
fn agent_error(message: String) -> Response {
    if message.contains("不存在") {
        failure(GuguError::NotFound(message))
    } else {
        failure(GuguError::BadRequest(message))
    }
}

async fn overview(State(state): State<AppState>) -> Response {
    let settings = state.agent.settings();
    Json(json!({
        "enabled": state.agent.enabled(),
        "terminal": settings.terminal,
        "allow": settings.allow.iter().map(|policy| policy.as_str()).collect::<Vec<_>>(),
        "max_sessions": settings.max_sessions,
        "turn_timeout_secs": settings.turn_timeout_secs,
        "agents": state.agent.agents(),
        "local": gugu_core::config::LOCAL_NODE_NAME,
        "local_name": state.nodes.local_name(),
        "nodes": state.nodes.views(&state.manager, state.terminal_enabled),
    }))
    .into_response()
}

async fn list_sessions(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "enabled": state.agent.enabled(),
        "sessions": state.agent.list(),
    }))
}

async fn create_session(
    State(state): State<AppState>,
    Json(body): Json<CreateRequest>,
) -> Response {
    match state.agent.create(body).await {
        Ok(meta) => (StatusCode::CREATED, Json(meta)).into_response(),
        Err(message) => agent_error(message),
    }
}

#[derive(Debug, Deserialize)]
struct DetailQuery {
    #[serde(default)]
    limit: usize,
}

async fn session_detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<DetailQuery>,
) -> Response {
    match state.agent.detail(&id, query.limit) {
        Ok(detail) => Json::<SessionDetail>(detail).into_response(),
        Err(message) => agent_error(message),
    }
}

async fn remove_session(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.agent.remove(&id).await {
        Ok(()) => Json(json!({ "ok": true, "id": id })).into_response(),
        Err(message) => agent_error(message),
    }
}

#[derive(Debug, Deserialize)]
struct PromptBody {
    text: String,
}

async fn prompt(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PromptBody>,
) -> Response {
    match state.agent.prompt(&id, &body.text).await {
        Ok(result) => Json::<PromptResult>(result).into_response(),
        Err(message) => agent_error(message),
    }
}

async fn cancel(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.agent.cancel(&id) {
        Ok(()) => Json(json!({ "ok": true, "id": id })).into_response(),
        Err(message) => agent_error(message),
    }
}

async fn close(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.agent.close(&id).await {
        Ok(meta) => Json(meta).into_response(),
        Err(message) => agent_error(message),
    }
}

async fn resume(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.agent.resume(&id).await {
        Ok(meta) => Json(meta).into_response(),
        Err(message) => agent_error(message),
    }
}

/// 事件流：先给一份元信息，再推送增量事件。
async fn events(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = state.agent.session(&id) else {
        return failure(GuguError::NotFound(format!(
            "会话 {id} 不存在或没有运行中的连接"
        )));
    };
    // WebSocket 不受同源策略约束，与内置终端同一道检查。
    let has_key = state.api_key.as_deref().is_some_and(|key| !key.is_empty());
    if !crate::terminal::origin_allowed(&headers, has_key) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "事件流只接受同源页面连接" })),
        )
            .into_response();
    }
    ws.on_upgrade(move |socket| stream(socket, session))
        .into_response()
}

async fn stream(mut socket: WebSocket, session: Arc<crate::agent::runtime::Session>) {
    let meta = {
        let meta = session
            .meta
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        meta.clone()
    };
    if socket
        .send(Message::Text(
            json!({ "type": "snapshot", "meta": meta })
                .to_string()
                .into(),
        ))
        .await
        .is_err()
    {
        return;
    }
    let mut rx = session.subscribe();
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(record) => {
                        let Ok(text) = serde_json::to_string(&record) else { continue };
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        let notice = json!({ "type": "lagged", "skipped": skipped }).to_string();
                        if socket.send(Message::Text(notice.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    // 浏览器会发关闭帧，连接出错也走同一条收尾路径。
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

// ── 从节点能力端点 ──────────────────────────────────────
//
// 中心节点的 agent 子进程运行在中心，文件与命令要落在会话选中的节点上，
// 因此从节点把这五项能力暴露成内部端点。认证由 `/api/v1` 的统一中间件负责。

async fn exec_read(State(state): State<AppState>, Json(body): Json<ReadBody>) -> Response {
    let scope = state.fs.clone();
    let job = tokio::task::spawn_blocking(move || {
        gugu_core::fs::read(&scope, &body.path, 0)
            .map(|file| ReadResponse {
                content: crate::agent::capability::slice_lines(
                    &file.content,
                    body.line,
                    body.limit,
                ),
            })
            .map_err(|error| error.to_string())
    });
    match job.await {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(message)) => agent_error(message),
        Err(error) => failure(GuguError::Internal(format!("读取被中断: {error}"))),
    }
}

async fn exec_write(State(state): State<AppState>, Json(body): Json<WriteBody>) -> Response {
    let scope = state.fs.clone();
    let job = tokio::task::spawn_blocking(move || {
        gugu_core::fs::write(&scope, &body.path, &body.content, true)
            .map(|_| OkResponse { ok: true })
            .map_err(|error| error.to_string())
    });
    match job.await {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(message)) => agent_error(message),
        Err(error) => failure(GuguError::Internal(format!("写入被中断: {error}"))),
    }
}

async fn exec_terminal(State(state): State<AppState>, Json(body): Json<ExecBody>) -> Response {
    if !state.agent.settings().terminal {
        return failure(GuguError::BadRequest(
            "该节点的 agent 命令执行已关闭（daemon.agent.terminal）".to_string(),
        ));
    }
    let spec = crate::agent::terminal::TerminalSpec {
        command: body.command,
        args: body.args,
        env: body.env,
        cwd: std::path::PathBuf::from(body.cwd),
    };
    match state.agent_terminals.create(&spec) {
        Ok(id) => Json(ExecResponse { id }).into_response(),
        Err(message) => agent_error(message),
    }
}

async fn exec_output(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<OutputBody>,
) -> Response {
    match state.agent_terminals.output(&id, body.limit) {
        Ok(output) => Json(OutputResponse {
            output: output.text,
            truncated: output.truncated,
            exit_code: output.exit_code,
        })
        .into_response(),
        Err(message) => agent_error(message),
    }
}

async fn exec_wait(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<WaitBody>,
) -> Response {
    let limit = body
        .timeout_ms
        .map(std::time::Duration::from_millis)
        .unwrap_or_else(|| std::time::Duration::from_secs(600));
    match tokio::time::timeout(limit, state.agent_terminals.wait(&id)).await {
        Ok(Ok(code)) => Json(ExitResponse { exit_code: code }).into_response(),
        Ok(Err(message)) => agent_error(message),
        Err(_) => Json(ExitResponse { exit_code: None }).into_response(),
    }
}

async fn exec_kill(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.agent_terminals.kill(&id) {
        Ok(()) => Json(OkResponse { ok: true }).into_response(),
        Err(message) => agent_error(message),
    }
}

async fn exec_release(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.agent_terminals.release(&id) {
        Ok(()) => Json(OkResponse { ok: true }).into_response(),
        Err(message) => agent_error(message),
    }
}
