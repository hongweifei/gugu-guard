//! 统计概览：进程总数的状态分布。

use axum::{extract::State, Json};
use gugu_core::process::ProcessStatus;

use crate::state::AppState;

use super::types::StatsResponse;

pub(super) async fn get_stats(State(state): State<AppState>) -> Json<StatsResponse> {
    let processes = state.manager.list_processes();
    let running = processes
        .iter()
        .filter(|p| matches!(p.status, ProcessStatus::Running))
        .count();
    let stopped = processes
        .iter()
        .filter(|p| matches!(p.status, ProcessStatus::Stopped))
        .count();
    let failed = processes
        .iter()
        .filter(|p| matches!(p.status, ProcessStatus::Failed(_)))
        .count();
    Json(StatsResponse::new(
        processes.len(),
        running,
        stopped,
        failed,
    ))
}
