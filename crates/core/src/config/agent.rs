//! ACP agent 配置：外部 agent 定义、并发上限与权限档位。
//!
//! 这里的 agent 指实现了 Agent Client Protocol 的外部程序（Claude Code、
//! Gemini CLI、Codex 等的 ACP 适配器）。守护进程作为客户端驱动它们，
//! 模型与提示词都在外部程序里，守护进程负责会话、权限与审计。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 权限档位：一次会话里允许外部 agent 对所选节点做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentPolicy {
    /// 只读：可读文件、检索与推理，不写文件、不执行命令。
    ReadOnly,
    /// 工作区内：读写与会话工作目录之内的文件，命令也限定在该目录。
    Workspace,
    /// 完全允许：文件与命令按节点的白名单与开关放行。
    Full,
}

impl AgentPolicy {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Workspace => "workspace",
            Self::Full => "full",
        }
    }

    /// 是否允许写入文件。
    #[must_use]
    pub fn allows_write(self) -> bool {
        matches!(self, Self::Workspace | Self::Full)
    }

    /// 是否允许在节点上执行命令。
    #[must_use]
    pub fn allows_terminal(self) -> bool {
        matches!(self, Self::Workspace | Self::Full)
    }

    /// 是否把作用范围限制在会话工作目录内。
    #[must_use]
    pub fn confines_to_workspace(self) -> bool {
        matches!(self, Self::Workspace)
    }
}

impl std::fmt::Display for AgentPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for AgentPolicy {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" | "ro" => Ok(Self::ReadOnly),
            "workspace" | "workdir" => Ok(Self::Workspace),
            "full" | "yolo" => Ok(Self::Full),
            other => Err(format!(
                "未知的权限档位 {other}，可选 read-only、workspace、full"
            )),
        }
    }
}

/// 一个外部 ACP agent 的启动方式。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEntry {
    /// 会话创建时引用的名字，同时用于审计。
    pub name: String,
    /// 面板上显示的名字；缺省用 `name`。
    #[serde(default)]
    pub label: Option<String>,
    /// 可执行文件或命令名，按 PATH 查找。
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// 传给子进程的环境变量，用于 API Key 之类的凭据。
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 默认工作目录；相对路径以配置文件所在目录为基准。
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

impl AgentEntry {
    /// 面板显示名：标签去空白后优先，否则用标识。
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(&self.name)
    }
}

/// `daemon.agent` 配置段。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// 是否启用 agent 功能。默认关闭。
    #[serde(default)]
    pub enabled: bool,
    /// 会话记录目录；相对路径以配置文件所在目录为基准。
    #[serde(default)]
    pub state_dir: Option<PathBuf>,
    /// 同时保持的会话数上限，含已关闭但仍在列表里的会话。
    #[serde(default = "default_max_sessions")]
    pub max_sessions: usize,
    /// 单轮提示的最长等待时间（秒）；到时先发取消再返回。
    #[serde(default = "default_turn_timeout")]
    pub turn_timeout_secs: u64,
    /// 单个终端保留的输出上限（字节），超出时保留尾部。
    #[serde(default = "default_output_limit")]
    pub output_limit: usize,
    /// 允许选择的权限档位。默认只读与工作区，完全允许需要在这里显式加入。
    #[serde(default = "default_policies")]
    pub allow: Vec<AgentPolicy>,
    /// 是否允许 agent 在节点上执行命令。
    #[serde(default = "crate::config::default_true")]
    pub terminal: bool,
    /// 外部 agent 定义。
    #[serde(default)]
    pub agents: Vec<AgentEntry>,
}

fn default_max_sessions() -> usize {
    4
}

fn default_turn_timeout() -> u64 {
    600
}

fn default_output_limit() -> usize {
    256 * 1024
}

fn default_policies() -> Vec<AgentPolicy> {
    vec![AgentPolicy::ReadOnly, AgentPolicy::Workspace]
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            state_dir: None,
            max_sessions: default_max_sessions(),
            turn_timeout_secs: default_turn_timeout(),
            output_limit: default_output_limit(),
            allow: default_policies(),
            terminal: true,
            agents: Vec::new(),
        }
    }
}

impl AgentConfig {
    /// 按名字找一个 agent 定义。
    #[must_use]
    pub fn agent(&self, name: &str) -> Option<&AgentEntry> {
        self.agents.iter().find(|entry| entry.name == name)
    }

    /// 该档位是否在允许列表里。
    #[must_use]
    pub fn allows(&self, policy: AgentPolicy) -> bool {
        self.allow.contains(&policy)
    }

    /// 校验配置本身，返回全部问题（空表示通过）。
    ///
    /// 这里只检查形状与冲突；命令是否存在留给创建会话时报错，
    /// 因为配置文件可能在编排阶段先写好、运行环境随后才装上位。
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.enabled && self.agents.is_empty() {
            problems.push("daemon.agent.enabled 为 true，但没有定义任何 agent".to_string());
        }
        if self.max_sessions == 0 {
            problems.push("daemon.agent.max_sessions 至少为 1".to_string());
        }
        if self.turn_timeout_secs == 0 {
            problems.push("daemon.agent.turn_timeout_secs 至少为 1".to_string());
        }
        if self.output_limit < 1024 {
            problems.push("daemon.agent.output_limit 至少为 1024".to_string());
        }
        if self.allow.is_empty() {
            problems.push("daemon.agent.allow 不能为空，至少保留 read-only".to_string());
        }
        let mut seen: Vec<&str> = Vec::new();
        for entry in &self.agents {
            let name = entry.name.trim();
            if name.is_empty() {
                problems.push("daemon.agent.agents 里有一项缺少 name".to_string());
                continue;
            }
            if !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                problems.push(format!(
                    "daemon.agent.agents 的名字 {name} 只能用字母、数字、-、_、."
                ));
            }
            if seen.contains(&name) {
                problems.push(format!("daemon.agent.agents 的名字 {name} 重复"));
            }
            seen.push(name);
            if entry.command.trim().is_empty() {
                problems.push(format!("agent {name} 缺少 command"));
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policies_round_trip_through_their_names() {
        for policy in [
            AgentPolicy::ReadOnly,
            AgentPolicy::Workspace,
            AgentPolicy::Full,
        ] {
            assert_eq!(policy.as_str().parse::<AgentPolicy>(), Ok(policy));
        }
    }

    #[test]
    fn policy_capabilities_follow_the_three_levels() {
        assert!(!AgentPolicy::ReadOnly.allows_write());
        assert!(!AgentPolicy::ReadOnly.allows_terminal());
        assert!(AgentPolicy::Workspace.allows_write());
        assert!(AgentPolicy::Workspace.confines_to_workspace());
        assert!(AgentPolicy::Full.allows_write());
        assert!(!AgentPolicy::Full.confines_to_workspace());
    }

    fn entry(name: &str) -> AgentEntry {
        AgentEntry {
            name: name.to_string(),
            label: None,
            command: "claude-code-acp".to_string(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
        }
    }

    #[test]
    fn enabled_without_agents_is_a_problem() {
        let config = AgentConfig {
            enabled: true,
            ..AgentConfig::default()
        };
        assert_eq!(
            config.problems(),
            ["daemon.agent.enabled 为 true，但没有定义任何 agent"]
        );
    }

    #[test]
    fn duplicated_or_blank_names_are_reported() {
        let config = AgentConfig {
            enabled: true,
            agents: vec![entry("claude"), entry("claude"), entry(" ")],
            ..AgentConfig::default()
        };
        let problems = config.problems();
        assert!(
            problems.iter().any(|problem| problem.contains("重复")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|problem| problem.contains("缺少 name")),
            "{problems:?}"
        );
    }

    #[test]
    fn display_name_falls_back_to_the_identifier() {
        let mut item = entry("claude");
        assert_eq!(item.display_name(), "claude");
        item.label = Some("  Claude Code  ".to_string());
        assert_eq!(item.display_name(), "Claude Code");
        item.label = Some("   ".to_string());
        assert_eq!(item.display_name(), "claude");
    }

    #[test]
    fn the_default_policy_set_excludes_full_access() {
        let config = AgentConfig::default();
        assert!(config.allows(AgentPolicy::ReadOnly));
        assert!(config.allows(AgentPolicy::Workspace));
        assert!(!config.allows(AgentPolicy::Full));
    }
}
