//! 基于 ACP 的外部 agent：会话、权限档位、节点能力与连接驱动。
//!
//! 守护进程作为 ACP 客户端驱动外部 agent（Claude Code、Gemini CLI、Codex 等的
//! ACP 适配器）。模型与提示词都在外部程序里，这里负责把会话、权限与审计落在
//! 守护进程自己的一侧：谁能做什么由 [`policy`] 判定，文件与命令落在会话选中的
//! 节点上（[`capability`]），会话与事件落盘（[`session`]），连接生命周期在
//! [`runtime`]。

pub(crate) mod capability;
pub mod policy;
pub mod runtime;
pub mod session;
pub mod terminal;

pub use policy::Verdict;
pub use runtime::{AgentRuntime, AgentView, CreateRequest, PromptResult, SessionDetail};
pub use session::{Event, EventRecord, SessionMeta, SessionStatus};
pub use terminal::TerminalTable;
