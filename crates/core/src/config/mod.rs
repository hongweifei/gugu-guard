//! 配置模型与读写。
//!
//! 子模块分工（对外路径由本文件 re-export 保持稳定）：
//! - [`daemon`]：守护进程与 Web 服务配置
//! - [`node`]：从节点配置与节点表校验
//! - [`process`]：进程配置、健康检查、日志告警与资源硬限
//! - [`paths`]：配置文件查找与路径规范化
//! - [`unknown`]：未知配置键的检出与拼写建议
//! - [`write`]：写回时与原文件底稿的合并

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use toml_edit::DocumentMut;

mod agent;
mod daemon;
mod node;
mod paths;
mod process;
mod unknown;
mod update;
mod write;

pub use agent::{AgentConfig, AgentEntry, AgentPolicy};
pub use daemon::{DaemonConfig, WebConfig, WebhookFormat};
pub use node::{duplicate_node_names, validate_nodes, NodeConfig};
pub use paths::{
    canonicalize_clean, default_config_path, path_to_forward_slashes, relativize_path,
    resolve_relative_path, select_config_path, strip_unc_prefix, CONFIG_FILE_NAME,
};
pub use process::{
    default_alert_cooldown, default_alert_window, default_fail_threshold, default_max_restarts,
    default_ready_timeout, default_restart_delay, default_restart_reset_secs, default_stop_timeout,
    default_true, port_from_url, HealthCheckConfig, HealthCheckType, LogAlertConfig, ProcessConfig,
};
pub use update::{save_auto, AutoUpdate, UpdateConfig, UpdateProvider};

/// Web/API 默认监听地址（配置缺省时的服务端语义）。
pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0";
/// 本机回环地址（客户端连接与 addr 为监听通配时的替身）。
pub const LOCALHOST: &str = "127.0.0.1";
/// 默认监听端口。
pub const DEFAULT_PORT: u16 = 9090;
/// 默认 PID 文件名（生成在配置文件同目录）。
pub const PID_FILE_NAME: &str = "gugu.pid";
/// 本机在节点表里的固定标识；从节点不能占用这个名字。
pub const LOCAL_NODE_NAME: &str = "local";

/// 只在启动时构建的配置段：改这些段要重启守护进程才生效。
#[derive(Debug, Clone, Copy)]
pub struct ScopeRule {
    /// 配置文件里的段名，如 `daemon.web`。
    pub scope: &'static str,
    /// 面板上的说明。
    pub label: &'static str,
}

pub const RESTART_SCOPES: &[ScopeRule] = &[
    ScopeRule {
        scope: "daemon.web",
        label: "监听地址、跨域、文件作用域与终端开关",
    },
    ScopeRule {
        scope: "daemon.api_key",
        label: "API 认证",
    },
    ScopeRule {
        scope: "daemon.node_name",
        label: "本机节点名",
    },
    ScopeRule {
        scope: "daemon.pid_file",
        label: "PID 文件位置",
    },
    ScopeRule {
        scope: "daemon.log_dir",
        label: "日志目录（已在运行的进程仍写原目录）",
    },
    ScopeRule {
        scope: "daemon.agent",
        label: "agent 运行时与权限档位",
    },
    ScopeRule {
        scope: "daemon.webstack",
        label: "Web 服务实例表",
    },
    ScopeRule {
        scope: "daemon.dbstack",
        label: "数据库实例表",
    },
    ScopeRule {
        scope: "daemon.certs",
        label: "证书巡检与签发",
    },
    ScopeRule {
        scope: "daemon.update",
        label: "自更新服务",
    },
    ScopeRule {
        scope: "nodes",
        label: "从节点表",
    },
];

/// 校验进程名：它同时是接口路径段与配置表键，不能为空或看起来像路径。
///
/// 名称本身允许中文与常见符号（接口会做百分号编码），但路径分隔符、控制字符、
/// 首尾空白以及 `.` / `..` 会让接口寻址或文件命名产生歧义，因此拒绝。
///
/// # Errors
/// 名称为空、带首尾空白、含控制字符或路径分隔符、或等于 `.` / `..` 时返回
/// `GuguError::ConfigError`，正文点出具体原因。
pub fn validate_process_name(name: &str) -> crate::error::Result<()> {
    use crate::error::GuguError;

    if name.trim().is_empty() {
        return Err(GuguError::ConfigError("进程名不能为空".into()));
    }
    if name.trim() != name {
        return Err(GuguError::ConfigError(format!(
            "进程名 '{name}' 首尾不能有空白"
        )));
    }
    if name == "." || name == ".." {
        return Err(GuguError::ConfigError(format!(
            "进程名 '{name}' 会被接口当成路径段，换一个名字"
        )));
    }
    if let Some(bad) = name
        .chars()
        .find(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return Err(GuguError::ConfigError(format!(
            "进程名 '{name}' 含有不能用于接口路径的字符 {bad:?}"
        )));
    }
    Ok(())
}

/// 配置文件里的备份名：`gugu.toml` → `gugu.toml.bak`。
fn backup_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    std::path::PathBuf::from(name)
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub processes: HashMap<String, ProcessConfig>,
    /// 中心节点纳管的从节点；空表示只有本机。
    #[serde(default)]
    pub nodes: Vec<NodeConfig>,
    /// 配置文件里存在、但结构体不认识的键，路径形如 `processes.web.memory_maxx`。
    /// 由 [`AppConfig::load`] 填充，供启动告警与 `gugu check` 提示；不参与序列化。
    #[serde(skip)]
    pub unknown_keys: Vec<String>,
}

impl AppConfig {
    /// 加载配置文件，文件不存在时返回默认配置。
    ///
    /// # Errors
    /// 文件存在但读取失败或解析失败时返回 `GuguError::ConfigError`。
    pub fn load(path: &std::path::Path) -> crate::error::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)
            .map_err(|e| crate::error::GuguError::ConfigError(format!("读取配置文件失败: {e}")))?;
        let mut config: Self = toml::from_str(&content)
            .map_err(|e| crate::error::GuguError::ConfigError(format!("解析配置文件失败: {e}")))?;
        config.unknown_keys = unknown::collect(&content, &config);
        // 统一路径分隔符，确保 Windows 上 \ 和 / 混用时不影响匹配
        config.normalize_paths();
        Ok(config)
    }

    /// 把加载时收集到的未知键逐条记进日志。
    ///
    /// 必须等日志初始化之后再调用：`load` 发生在解析 `log_dir` 之前，那时打日志会被丢弃。
    /// 未知键不阻止启动，但拼写或层级写错通常意味着某项设置没有生效。
    pub fn warn_unknown_keys(&self) {
        for key in &self.unknown_keys {
            tracing::warn!("配置里有不认识的键 {key}：该项被忽略，请检查拼写与层级");
        }
    }

    /// 文件管理没有白名单、监听的又不是回环地址时，把暴露面说清楚。
    ///
    /// 与未知键一样必须在日志初始化之后调用，否则这条提示会被丢弃。
    pub fn warn_open_browse(&self) {
        let web = &self.daemon.web;
        if !web.fs_roots.is_empty() {
            return;
        }
        let addr = web.addr.as_deref().unwrap_or(DEFAULT_BIND_ADDR);
        if crate::net::host_is_loopback(addr) {
            return;
        }
        if web.fs_write {
            tracing::warn!(
                "文件管理未设白名单（daemon.web.fs_roots）且已开启写权限，能访问面板的人可以修改任意文件；对外提供服务时请限定根目录"
            );
        } else {
            tracing::warn!(
                "文件管理未设白名单（daemon.web.fs_roots），能访问面板的人可以浏览任意目录；对外提供服务时请限定根目录"
            );
        }
    }

    /// 将配置保存到文件。
    ///
    /// 若目标文件已存在且可解析，则以原文件为底稿按字段覆盖值，
    /// 保留注释与未变动条目（绿色部署：手写说明不因一次 `add` 而丢失）。
    ///
    /// # Errors
    /// 创建目录、序列化或写入失败时返回 `GuguError::ConfigError`。
    pub fn save(&self, path: &std::path::Path) -> crate::error::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::error::GuguError::ConfigError(format!("创建目录失败: {e}")))?;
        }
        let mut normalized = self.clone();
        normalized.normalize_paths();
        let fresh = toml::to_string_pretty(&normalized)
            .map_err(|e| crate::error::GuguError::ConfigError(format!("序列化配置失败: {e}")))?;
        let base: Option<DocumentMut> = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.parse::<DocumentMut>().ok());
        let doc: DocumentMut = match base {
            Some(mut base_doc) => {
                let fresh_doc = fresh.parse::<DocumentMut>().map_err(|e| {
                    crate::error::GuguError::ConfigError(format!("解析配置失败: {e}"))
                })?;
                // 默认值合集：文件里没有、提交值又等于默认的键不写进去，
                // 免得给模型加字段后，旧文件被一次同值保存多出一批默认行。
                let defaults = toml::to_string_pretty(&Self::default())
                    .map_err(|e| {
                        crate::error::GuguError::ConfigError(format!("序列化默认配置失败: {e}"))
                    })?
                    .parse::<DocumentMut>()
                    .map_err(|e| {
                        crate::error::GuguError::ConfigError(format!("解析默认配置失败: {e}"))
                    })?;
                write::merge_tables(
                    base_doc.as_table_mut(),
                    fresh_doc.as_table(),
                    defaults.as_table(),
                );
                base_doc
            }
            None => fresh
                .parse::<DocumentMut>()
                .map_err(|e| crate::error::GuguError::ConfigError(format!("解析配置失败: {e}")))?,
        };
        crate::atomic::write(path, doc.to_string().as_bytes())
            .map_err(|e| crate::error::GuguError::ConfigError(format!("写入配置文件失败: {e}")))?;
        Ok(())
    }

    /// 解析配置文本但不动磁盘。
    ///
    /// 与 [`AppConfig::load`]、[`AppConfig::write_raw`] 共用同一套规则：
    /// 收集未知键并统一路径分隔符，解析后的视图与启动时读到的一致。
    ///
    /// # Errors
    /// 文本不是合法 TOML 或字段类型不符时返回 `GuguError::ConfigError`。
    pub fn parse(raw: &str) -> crate::error::Result<Self> {
        let mut config: Self = toml::from_str(raw)
            .map_err(|e| crate::error::GuguError::ConfigError(format!("解析配置失败: {e}")))?;
        config.unknown_keys = unknown::collect(raw, &config);
        config.normalize_paths();
        Ok(config)
    }

    /// 把原始 TOML 文本写入配置文件，返回解析后的配置。
    ///
    /// 与 [`AppConfig::save`] 的分工：`save` 由结构化字段生成文本并按原底稿合并，
    /// 这里原样落盘调用方给的文本（保留手写注释与顺序）。两条路径都先解析校验，
    /// 解析失败时不改动磁盘上的文件。
    ///
    /// 原文件存在时先复制为 `<文件名>.bak`，便于改错后回滚。
    ///
    /// # Errors
    /// 解析失败、备份失败或写入失败时返回 `GuguError::ConfigError`。
    pub fn write_raw(path: &std::path::Path, raw: &str) -> crate::error::Result<Self> {
        let config = Self::parse(raw)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::error::GuguError::ConfigError(format!("创建目录失败: {e}")))?;
        }
        if path.exists() {
            let backup = backup_path(path);
            std::fs::copy(path, &backup).map_err(|e| {
                crate::error::GuguError::ConfigError(format!("备份原配置失败: {e}"))
            })?;
        }
        crate::atomic::write(path, raw.as_bytes())
            .map_err(|e| crate::error::GuguError::ConfigError(format!("写入配置文件失败: {e}")))?;
        Ok(config)
    }

    /// 全部配置问题：错误与未知键告警都在这里，供设置页一次性展示。
    ///
    /// 未知键也在这里，因为设置页要把它们展示成提示；但未知键不阻止启动
    /// （`load` 只告警），所以保存与重启这类「必须先能起来」的动作改用
    /// [`Self::blocking_problems`]。
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        let mut problems: Vec<String> = self
            .unknown_keys
            .iter()
            .map(|key| format!("不认识的键 {key}：该项被忽略，请检查拼写与层级"))
            .collect();
        problems.extend(self.blocking_problems());
        problems
    }

    /// 会让守护进程起不来的问题；未知键不算：它只是被忽略。
    ///
    /// 只做形状与取值校验，不探测外部环境（对外地址缺 Key 这类暴露面检查
    /// 在启动时由服务端执行），因此校验通过不代表重启一定能起来。
    #[must_use]
    pub fn blocking_problems(&self) -> Vec<String> {
        let mut problems: Vec<String> = Vec::new();
        if let Err(error) = self.daemon.web.validate() {
            problems.push(error.to_string());
        }
        problems.extend(self.node_problems());
        problems.extend(self.daemon.agent.problems());
        if let Err(error) = self.daemon.certs.validate() {
            problems.push(format!("daemon.certs: {error}"));
        }
        if let Err(error) = self.daemon.update.validate() {
            problems.push(format!("daemon.update: {error}"));
        }
        for (name, process) in &self.processes {
            if let Err(error) = validate_process_name(name) {
                problems.push(error.to_string());
            }
            if let Err(error) = process.validate() {
                problems.push(format!("processes.{name}: {error}"));
            }
        }
        problems.extend(
            crate::manager::topological_sort(&self.processes)
                .err()
                .map(|error| error.to_string()),
        );
        problems
    }

    /// 相对启动快照需要重启守护进程才生效的配置段。
    ///
    /// 热重载只替换进程表、节点表与通知目标；监听地址、认证、文件作用域、
    /// 各子系统与 agent 运行时都在启动时一次性构建，改这些段必须重启。
    #[must_use]
    pub fn restart_fields(&self, running: &Self) -> Vec<&'static str> {
        RESTART_SCOPES
            .iter()
            .filter(|rule| self.scope_digest(rule.scope) != running.scope_digest(rule.scope))
            .map(|rule| rule.scope)
            .collect()
    }

    /// 段内容的可比较摘要：同一段在两次加载下序列化结果一致即视为未改动。
    fn scope_digest(&self, scope: &str) -> Option<String> {
        let value = match scope {
            "daemon.web" => serde_json::to_value(&self.daemon.web),
            "daemon.api_key" => serde_json::to_value(&self.daemon.api_key),
            "daemon.node_name" => serde_json::to_value(&self.daemon.node_name),
            "daemon.pid_file" => serde_json::to_value(&self.daemon.pid_file),
            "daemon.log_dir" => serde_json::to_value(&self.daemon.log_dir),
            "daemon.agent" => serde_json::to_value(&self.daemon.agent),
            "daemon.webstack" => serde_json::to_value(&self.daemon.webstack),
            "daemon.dbstack" => serde_json::to_value(&self.daemon.dbstack),
            "daemon.certs" => serde_json::to_value(&self.daemon.certs),
            "daemon.update" => serde_json::to_value(&self.daemon.update),
            "nodes" => serde_json::to_value(&self.nodes),
            _ => return None,
        };
        value.ok().map(|value| value.to_string())
    }

    pub fn normalize_paths(&mut self) {
        for proc in self.processes.values_mut() {
            proc.normalize_paths();
        }
    }

    #[must_use]
    pub fn server_addr(&self) -> String {
        let addr = self.daemon.web.addr.as_deref().unwrap_or(LOCALHOST);
        let port = self.daemon.web.port.unwrap_or(DEFAULT_PORT);
        format!("{addr}:{port}")
    }

    /// 节点表的问题列表（空表示通过）。
    #[must_use]
    pub fn node_problems(&self) -> Vec<String> {
        validate_nodes(&self.nodes)
    }

    /// 本机在节点表里的显示名：`daemon.node_name` 去空白后的值；
    /// `None` 表示没有配置，由节点注册表退回主机名。
    #[must_use]
    pub fn local_node_name(&self) -> Option<String> {
        self.daemon
            .node_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    }
}
