//! 配置文件管理：读取声明态配置、校验、保存与热重载。
//!
//! 面板上的设置页只改这一份文件；改动分成两类：
//! - 进程表、节点表与通知目标走热重载，保存即生效；
//! - 监听地址、认证、文件作用域与各子系统在启动时构建，保存后要重启。
//!
//! 两条保存路径共用同一套校验：解析失败或校验不通过时不写盘。

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use gugu_core::config::{AppConfig, DaemonConfig, NodeConfig, RESTART_SCOPES};
use gugu_core::error::GuguError;
use serde::{Deserialize, Serialize};

use super::types::ApiError;
use crate::state::{AppState, NO_CONFIG};

// ── 响应类型 ──────────────────────────────────────────────

/// 设置页的读取结果：声明态配置、原文、校验问题与需重启的段。
#[derive(Serialize)]
pub(super) struct ConfigView {
    /// 配置文件绝对路径；未绑定配置文件时为 `null`。
    path: Option<String>,
    /// 配置文件所在目录，设置页用来解释相对路径。
    dir: Option<String>,
    exists: bool,
    /// 文件原文，原样显示在「原始 TOML」编辑器里。
    raw: String,
    /// 当前进程是否允许写配置：`daemon.web.config_write` 打开，且面板不是
    /// 「对外监听又没有 API Key」的裸奔状态。
    writable: bool,
    /// 不能写的原因；`writable` 为 true 时是 `null`。
    readonly_reason: Option<String>,
    /// 解析后的配置；解析失败时为 `null`，此时仍可修原文。
    config: Option<AppConfig>,
    problems: Vec<String>,
    /// 相对启动快照发生变化、需要重启才生效的段。
    restart: Vec<RestartView>,
}

#[derive(Serialize)]
pub(super) struct RestartView {
    scope: &'static str,
    label: &'static str,
}

/// 保存结果：写盘成功并尽量热重载，同时把仍需重启的段交回前端。
#[derive(Serialize)]
pub(super) struct ApplyView {
    path: String,
    /// 热重载是否成功；`false` 表示文件已保存但运行态没跟上，需重启。
    reloaded: bool,
    reload_error: Option<String>,
    restart: Vec<RestartView>,
    problems: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct CheckView {
    problems: Vec<String>,
}

// ── 请求体 ──────────────────────────────────────────────

/// 设置页管理的两段：守护进程配置与从节点表。
///
/// 进程表不在这里提交：进程由进程视图与 `gugu add/remove` 维护，
/// 设置页保存时以磁盘上的进程表为基线，避免把别处的改动覆盖回去。
#[derive(Deserialize)]
pub(super) struct SaveConfig {
    daemon: DaemonConfig,
    #[serde(default)]
    nodes: Vec<NodeConfig>,
}

#[derive(Deserialize)]
pub(super) struct SaveRaw {
    raw: String,
}

#[derive(Deserialize)]
pub(super) struct CheckRequest {
    /// 待校验的原文；与 `daemon` 二选一。
    raw: Option<String>,
    daemon: Option<DaemonConfig>,
    #[serde(default)]
    nodes: Vec<NodeConfig>,
}

// ── handler ──────────────────────────────────────────────

/// 读取当前配置：文件、声明态与校验结论。
pub(super) async fn show(State(state): State<AppState>) -> Response {
    Json(read_view(&state)).into_response()
}

/// 校验但不写盘；前端在编辑过程中用它与保存前的最终确认。
///
/// 校验失败也返回 200 + 问题清单：调用方要的是结论，不是异常。
pub(super) async fn check(
    State(state): State<AppState>,
    Json(body): Json<CheckRequest>,
) -> Response {
    let problems = match body.raw {
        Some(raw) => match AppConfig::parse(&raw) {
            Ok(config) => config.problems(),
            Err(error) => vec![error.to_string()],
        },
        None => match body.daemon {
            Some(daemon) => match baseline(&state) {
                Ok(mut config) => {
                    config.daemon = daemon;
                    config.nodes = body.nodes;
                    config.problems()
                }
                Err(error) => return reject(error),
            },
            None => vec!["请求里既没有 raw 也没有 daemon".into()],
        },
    };
    Json(CheckView { problems }).into_response()
}

/// 按结构化字段保存：以原文件为底稿合并，保留注释与未变动条目。
pub(super) async fn save(State(state): State<AppState>, Json(body): Json<SaveConfig>) -> Response {
    if let Some(blocked) = writable_guard(&state) {
        return blocked;
    }
    let Some(path) = state.config_path.clone() else {
        return unavailable();
    };
    let mut config = match baseline(&state) {
        Ok(config) => config,
        Err(error) => return reject(error),
    };
    config.daemon = body.daemon;
    config.nodes = body.nodes;
    // 未知键只是告警（启动也照常运行），不能把设置页永久锁死：它不在这里拦。
    let problems = config.blocking_problems();
    if !problems.is_empty() {
        return invalid(problems);
    }
    match config.save(&path) {
        Ok(()) => apply(&state, &path).await,
        Err(error) => reject(error),
    }
}

/// 按原文保存：保留手写注释与顺序，解析失败时不改动磁盘。
pub(super) async fn save_raw(State(state): State<AppState>, Json(body): Json<SaveRaw>) -> Response {
    if let Some(blocked) = writable_guard(&state) {
        return blocked;
    }
    let Some(path) = state.config_path.clone() else {
        return unavailable();
    };
    // 先解析并校验，确认能启动之后才动磁盘。反过来的话，被拒的配置已经覆盖了
    // 原文件，而守护进程仍按旧配置运行——重启时才暴露问题。
    let parsed = match AppConfig::parse(&body.raw) {
        Ok(config) => config,
        Err(error) => return reject(error),
    };
    let problems = parsed.blocking_problems();
    if !problems.is_empty() {
        return invalid(problems);
    }
    match AppConfig::write_raw(&path, &body.raw) {
        Ok(_) => apply(&state, &path).await,
        Err(error) => reject(error),
    }
}

// ── 内部 ──────────────────────────────────────────────

fn read_view(state: &AppState) -> ConfigView {
    let writable = state.config_writable();
    let readonly_reason = state.config_blocked();
    let Some(path) = state.config_path.as_ref() else {
        return ConfigView {
            path: None,
            dir: None,
            exists: false,
            raw: String::new(),
            writable,
            readonly_reason,
            config: Some(AppConfig::default()),
            problems: vec!["当前进程没有绑定配置文件：设置以启动参数为准".into()],
            restart: Vec::new(),
        };
    };
    let exists = path.exists();
    // 存在但读不到（权限、路径是目录、IO 错误）必须给出明确问题：
    // 原实现把错误吞成空串，编辑器显示空文件，用户一保存就把配置清空。
    let (raw, config, problems) = if exists {
        match std::fs::read_to_string(path) {
            Ok(raw) => match AppConfig::parse(&raw) {
                Ok(config) => {
                    let problems = config.problems();
                    (raw, Some(config), problems)
                }
                Err(error) => (raw, None, vec![error.to_string()]),
            },
            Err(error) => (
                String::new(),
                None,
                vec![format!(
                    "读取配置文件原文失败：{}（{error}）",
                    path.display()
                )],
            ),
        }
    } else {
        // 文件尚不存在（首次启动）不算错误：编辑器给空原文与默认配置。
        (
            String::new(),
            Some(AppConfig::load(path).unwrap_or_default()),
            Vec::new(),
        )
    };
    let restart = config
        .as_ref()
        .map(|config| restarts(config, &state.boot_config))
        .unwrap_or_default();
    ConfigView {
        path: Some(path.display().to_string()),
        dir: path
            .parent()
            .map(|dir| dir.display().to_string())
            .filter(|dir| !dir.is_empty()),
        exists,
        raw,
        writable,
        readonly_reason,
        config,
        problems,
        restart,
    }
}

/// 写盘后重新加载，并把「还需重启」的段算出来。
async fn apply(state: &AppState, path: &std::path::Path) -> Response {
    let saved = match AppConfig::load(path) {
        Ok(config) => config,
        Err(error) => return reject(error),
    };
    let problems = saved.problems();
    let (reloaded, reload_error) = match state.manager.reload_config(&saved).await {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error.to_string())),
    };
    Json(ApplyView {
        path: path.display().to_string(),
        reloaded,
        reload_error,
        restart: restarts(&saved, &state.boot_config),
        problems,
    })
    .into_response()
}

fn restarts(saved: &AppConfig, running: &AppConfig) -> Vec<RestartView> {
    saved
        .restart_fields(running)
        .into_iter()
        .map(|scope| RestartView {
            scope,
            label: RESTART_SCOPES
                .iter()
                .find(|rule| rule.scope == scope)
                .map_or("", |rule| rule.label),
        })
        .collect()
}

/// 磁盘上的声明态配置：设置页提交的是管理段，其余部分以它为准。
fn baseline(state: &AppState) -> Result<AppConfig, GuguError> {
    let Some(path) = state.config_path.as_ref() else {
        return Err(GuguError::Internal(NO_CONFIG.into()));
    };
    AppConfig::load(path)
}

fn unavailable() -> Response {
    reject(GuguError::Internal(NO_CONFIG.into()))
}

/// 写配置前的门槛：可写返回 None，否则给出带原因的错误响应。
///
/// 重启守护进程走同一道门槛：能改配置的人才能让服务停一下再起来。
pub(super) fn writable_guard(state: &AppState) -> Option<Response> {
    let reason = state.config_blocked()?;
    if state.config_path.is_none() {
        return Some(unavailable());
    }
    Some(reject(GuguError::ConfigReadOnly(reason)))
}

fn invalid(problems: Vec<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(ApiError::new(format!(
            "配置有 {} 处问题：{}",
            problems.len(),
            problems.join("；")
        ))),
    )
        .into_response()
}

fn reject(error: GuguError) -> Response {
    super::failure(error)
}
