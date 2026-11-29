//! 会话模型与落盘。
//!
//! 每个会话一个目录：`meta.json` 存身份与状态，`events.jsonl` 追加事件。
//! 事件是面板回放与审计核对用的原始记录，重启后仍能读出来；
//! 能否接着对话取决于外部 agent 是否支持 `session/load`，不支持时如实标注。

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use gugu_core::config::AgentPolicy;
use serde::{Deserialize, Serialize};

/// 单个会话保留的事件条数上限；超出后按文件大小强制轮转到 `.1`。
const MAX_EVENT_BYTES: u64 = 8 * 1024 * 1024;
/// 详情接口默认返回的事件条数。
pub const DEFAULT_EVENTS: usize = 500;

/// 会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionStatus {
    /// 正在启动 agent 子进程并初始化。
    Connecting,
    /// 连接就绪，可以发提示。
    Ready,
    /// 正在跑一轮提示。
    Busy,
    /// 已关闭；历史保留。
    Closed,
    /// 启动或运行失败；`note` 里是原因。
    Failed,
}

impl SessionStatus {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Ready => "ready",
            Self::Busy => "busy",
            Self::Closed => "closed",
            Self::Failed => "failed",
        }
    }

    /// 界面与命令行里的中文说法，与 `as_str` 一一对应。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "连接中",
            Self::Ready => "就绪",
            Self::Busy => "运行中",
            Self::Closed => "已关闭",
            Self::Failed => "失败",
        }
    }

    /// 是否还能发提示。
    #[must_use]
    pub fn is_live(self) -> bool {
        matches!(self, Self::Ready | Self::Busy)
    }
}

/// 会话的身份与当前状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    /// 配置里的 agent 标识。
    pub agent: String,
    /// 面板显示名。
    pub agent_label: String,
    /// `local` 或从节点标识。
    pub node: String,
    pub node_label: String,
    /// 会话工作目录，绝对路径。
    pub cwd: String,
    pub policy: AgentPolicy,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub status: SessionStatus,
    /// 外部 agent 分配的会话标识；初始化完成后填上。
    pub acp_session_id: Option<String>,
    /// 外部 agent 声明支持 `session/load`，重启后可以接着聊。
    pub loadable: bool,
    /// 本次连接是否通过 `session/load` 续接。
    pub resumed: bool,
    /// 已完成的提示轮数。
    pub turns: u32,
    /// 关闭原因或失败原因；正常时为空。
    pub note: String,
}

impl SessionMeta {
    /// 视图层需要的最小集合：列表接口直接用这个结构。
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.status.is_live()
    }
}

/// 一条可以展示、也可以落盘的事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub event: Event,
}

/// 会话里发生的事。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// 状态变化。
    Status { state: String, note: String },
    /// agent 的回复片段。
    Message { text: String },
    /// agent 回显的用户消息。
    UserMessage { text: String },
    /// agent 的内部推理片段。
    Thought { text: String },
    /// 工具调用及其状态。
    Tool {
        id: String,
        title: String,
        kind: String,
        status: String,
    },
    /// 计划条目。
    Plan { entries: Vec<String> },
    /// 权限裁决。
    Permission {
        tool: String,
        decision: String,
        reason: String,
    },
    /// 一轮结束。
    Stop { reason: String },
    /// 运行期错误。
    Error { message: String },
}

impl Event {
    #[cfg(test)]
    fn kind(&self) -> &'static str {
        match self {
            Self::Status { .. } => "status",
            Self::Message { .. } => "message",
            Self::UserMessage { .. } => "user_message",
            Self::Thought { .. } => "thought",
            Self::Tool { .. } => "tool",
            Self::Plan { .. } => "plan",
            Self::Permission { .. } => "permission",
            Self::Stop { .. } => "stop",
            Self::Error { .. } => "error",
        }
    }
}

/// 会话记录的目录，一个会话一个子目录。
#[derive(Debug, Clone)]
pub struct SessionStore {
    root: PathBuf,
}

impl SessionStore {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.root.join("sessions").join(id)
    }

    /// 写入会话元信息：先写临时文件再改名，中途失败不会留下半个 JSON。
    ///
    /// # Errors
    /// 目录或文件创建、序列化、写入失败时返回原因。
    pub fn save_meta(&self, meta: &SessionMeta) -> Result<(), String> {
        let dir = self.dir(&meta.id);
        std::fs::create_dir_all(&dir).map_err(|error| format!("创建会话目录失败: {error}"))?;
        let text = serde_json::to_string_pretty(meta)
            .map_err(|error| format!("序列化会话失败: {error}"))?;
        let temp = dir.join(".meta.json.tmp");
        std::fs::write(&temp, text).map_err(|error| format!("写入会话失败: {error}"))?;
        std::fs::rename(&temp, dir.join("meta.json"))
            .map_err(|error| format!("保存会话失败: {error}"))
    }

    /// 追加一条事件；文件超过上限时先轮转。
    ///
    /// 事件体量小（一行几百字节），这里的同步追加发生在连接驱动任务里，
    /// 直接写内存页缓存，不额外派生阻塞任务。
    ///
    /// # Errors
    /// 目录创建或写入失败时返回原因。
    pub fn append(&self, id: &str, record: &EventRecord) -> Result<(), String> {
        let dir = self.dir(id);
        std::fs::create_dir_all(&dir).map_err(|error| format!("创建会话目录失败: {error}"))?;
        let path = dir.join("events.jsonl");
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > MAX_EVENT_BYTES {
                let _ = std::fs::rename(&path, dir.join("events.jsonl.1"));
            }
        }
        let line =
            serde_json::to_string(record).map_err(|error| format!("序列化事件失败: {error}"))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| format!("打开事件文件失败: {error}"))?;
        file.write_all(line.as_bytes())
            .and_then(|()| file.write_all(b"\n"))
            .map_err(|error| format!("写入事件失败: {error}"))
    }

    /// 读回最近 `limit` 条事件，按时间顺序返回。
    ///
    /// # Errors
    /// 事件文件存在但读取失败时返回原因。
    pub fn read_events(&self, id: &str, limit: usize) -> Result<Vec<EventRecord>, String> {
        let path = self.dir(id).join("events.jsonl");
        let limit = limit.max(1);
        let Ok(mut file) = File::open(&path) else {
            return Ok(Vec::new());
        };
        let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        // 事件行普遍在 200 字节上下，只读尾部一段就够；读多了再往前补。
        let mut window = (limit as u64 * 512).clamp(64 * 1024, MAX_EVENT_BYTES);
        let records = loop {
            let start = size.saturating_sub(window);
            file.seek(SeekFrom::Start(start))
                .map_err(|error| format!("定位事件文件失败: {error}"))?;
            let mut text = String::new();
            file.read_to_string(&mut text)
                .map_err(|error| format!("读取事件失败: {error}"))?;
            let lines: Vec<&str> = text.lines().collect();
            let usable: Vec<&str> = if start > 0 {
                // 第一行可能被截断，丢掉。
                lines.into_iter().skip(1).collect()
            } else {
                lines
            };
            let parsed: Vec<EventRecord> = usable
                .iter()
                .filter_map(|line| serde_json::from_str::<EventRecord>(line.trim()).ok())
                .collect();
            if parsed.len() >= limit || start == 0 {
                let mut tail = parsed;
                if tail.len() > limit {
                    tail.drain(..tail.len() - limit);
                }
                break tail;
            }
            window = (window * 4).min(MAX_EVENT_BYTES);
        };
        Ok(records)
    }

    /// 列出全部会话的元信息，按创建时间倒序。
    ///
    /// # Errors
    /// 会话根目录不可读时返回原因。
    pub fn load_all(&self) -> Result<Vec<SessionMeta>, String> {
        let dir = self.root.join("sessions");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut metas: Vec<SessionMeta> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path().join("meta.json");
            let Ok(mut file) = File::open(&path) else {
                continue;
            };
            let mut text = String::new();
            if file.read_to_string(&mut text).is_err() {
                continue;
            }
            if let Ok(meta) = serde_json::from_str::<SessionMeta>(&text) {
                metas.push(meta);
            }
        }
        metas.sort_by_key(|meta| std::cmp::Reverse(meta.created_at));
        Ok(metas)
    }

    /// 删除一个会话的全部记录。
    ///
    /// # Errors
    /// 目录存在但删除失败时返回原因。
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let dir = self.dir(id);
        if !dir.exists() {
            return Ok(());
        }
        std::fs::remove_dir_all(&dir).map_err(|error| format!("删除会话失败: {error}"))
    }

    /// 统计一个会话的事件条数，用于列表展示与诊断。
    #[must_use]
    pub fn count_events(&self, id: &str) -> usize {
        let path = self.dir(id).join("events.jsonl");
        let Ok(file) = File::open(path) else {
            return 0;
        };
        BufReader::new(file).lines().count()
    }
}

/// 会话标识：时间戳 + 进程递增序号，跨重启不重复，也便于按时间排序。
#[must_use]
pub fn new_session_id(seq: u64) -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    format!("s{millis:x}-{seq:04x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gugu-agent-store-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn meta(id: &str) -> SessionMeta {
        let now = Utc::now();
        SessionMeta {
            id: id.to_string(),
            title: "排查部署失败".to_string(),
            agent: "claude".to_string(),
            agent_label: "Claude Code".to_string(),
            node: "local".to_string(),
            node_label: "本机".to_string(),
            cwd: "D:/work/demo".to_string(),
            policy: AgentPolicy::Workspace,
            created_at: now,
            updated_at: now,
            status: SessionStatus::Ready,
            acp_session_id: Some("acp-1".to_string()),
            loadable: true,
            resumed: false,
            turns: 1,
            note: String::new(),
        }
    }

    fn record(text: &str) -> EventRecord {
        EventRecord {
            at: Utc::now(),
            event: Event::Message {
                text: text.to_string(),
            },
        }
    }

    #[test]
    fn meta_round_trips_through_the_store() {
        let root = temp_root();
        let store = SessionStore::new(root.clone());
        store.save_meta(&meta("s1")).expect("保存");
        let loaded = store.load_all().expect("读取");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "s1");
        assert_eq!(loaded[0].policy, AgentPolicy::Workspace);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn events_are_appended_and_read_back_in_order() {
        let root = temp_root();
        let store = SessionStore::new(root.clone());
        for index in 0..10 {
            store
                .append("s1", &record(&format!("第 {index} 条")))
                .expect("追加");
        }
        let events = store.read_events("s1", 3).expect("读取");
        assert_eq!(events.len(), 3);
        match &events[2].event {
            Event::Message { text } => assert_eq!(text, "第 9 条"),
            other => panic!("事件类型不对: {other:?}"),
        }
        assert_eq!(store.count_events("s1"), 10);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_session_reads_as_empty() {
        let root = temp_root();
        let store = SessionStore::new(root.clone());
        assert!(store.read_events("nope", 10).expect("读取").is_empty());
        assert!(store.load_all().expect("读取").is_empty());
        store.remove("nope").expect("删除不存在的会话不算错");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_kinds_are_stable_for_the_panel() {
        let cases = [
            (
                Event::Status {
                    state: "ready".into(),
                    note: String::new(),
                },
                "status",
            ),
            (Event::Message { text: "x".into() }, "message"),
            (Event::UserMessage { text: "x".into() }, "user_message"),
            (Event::Thought { text: "x".into() }, "thought"),
            (
                Event::Tool {
                    id: "t1".into(),
                    title: "读文件".into(),
                    kind: "read".into(),
                    status: "completed".into(),
                },
                "tool",
            ),
            (
                Event::Stop {
                    reason: "end_turn".into(),
                },
                "stop",
            ),
            (
                Event::Error {
                    message: "x".into(),
                },
                "error",
            ),
        ];
        for (event, kind) in cases {
            assert_eq!(event.kind(), kind);
            let json = serde_json::to_value(&event).expect("序列化");
            assert_eq!(json["type"], kind, "{json}");
        }
    }

    #[test]
    fn session_ids_are_distinct_and_sortable() {
        let first = new_session_id(1);
        let second = new_session_id(2);
        assert_ne!(first, second);
        assert!(first.starts_with('s'));
    }
}
