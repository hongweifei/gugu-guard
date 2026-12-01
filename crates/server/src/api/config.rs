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
use crate::state::AppState;

/// 没有 `-c` 绑定配置文件时的统一说明。
const NO_CONFIG: &str = "当前进程没有绑定配置文件，请在命令行指定 -c";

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
    /// 当前进程是否允许写配置（复用 `daemon.web.fs_write`）。
    writable: bool,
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
    let Some(path) = state.config_path.clone() else {
        return unavailable();
    };
    if !state.fs.writable() {
        return readonly();
    }
    let mut config = match baseline(&state) {
        Ok(config) => config,
        Err(error) => return reject(error),
    };
    config.daemon = body.daemon;
    config.nodes = body.nodes;
    let problems = config.problems();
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
    let Some(path) = state.config_path.clone() else {
        return unavailable();
    };
    if !state.fs.writable() {
        return readonly();
    }
    match AppConfig::write_raw(&path, &body.raw) {
        Ok(config) => {
            let problems = config.problems();
            if !problems.is_empty() {
                return invalid(problems);
            }
            apply(&state, &path).await
        }
        Err(error) => reject(error),
    }
}

// ── 内部 ──────────────────────────────────────────────

fn read_view(state: &AppState) -> ConfigView {
    let writable = state.fs.writable();
    let Some(path) = state.config_path.as_ref() else {
        return ConfigView {
            path: None,
            dir: None,
            exists: false,
            raw: String::new(),
            writable,
            config: Some(AppConfig::default()),
            problems: vec!["当前进程没有绑定配置文件：设置以启动参数为准".into()],
            restart: Vec::new(),
        };
    };
    let exists = path.exists();
    let raw = std::fs::read_to_string(path).unwrap_or_default();
    let (config, problems) = match AppConfig::load(path) {
        Ok(config) => {
            let problems = config.problems();
            (Some(config), problems)
        }
        Err(error) => (None, vec![error.to_string()]),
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

fn readonly() -> Response {
    reject(GuguError::ReadOnly)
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
