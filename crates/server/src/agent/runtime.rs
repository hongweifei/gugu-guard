//! ACP 连接驱动：把一次会话变成一条常驻连接。
//!
//! 守护进程在这里扮演 ACP 客户端：启动外部 agent 子进程、初始化、建会话或续接，
//! 然后按面板发来的命令跑提示、发取消、收通知与处理 agent 发来的文件、终端、
//! 权限请求。所有能力请求都转给 [`Capability`]，由它按权限档位与目标节点执行。
//!
//! 这里有一处必须遵守的约束：`connect_with` 的回调与入站请求处理不在同一个栈上，
//! 回调里可以等待响应，但请求处理函数里向对端发请求并等待会自锁。因此提示请求
//! 一律用 `ConnectionTo::spawn` 派生到连接上执行，处理函数只做本地能力调用。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    CancelNotification, ClientCapabilities, ContentBlock, ContentChunk, CreateTerminalRequest,
    CreateTerminalResponse, EnvVariable, FileSystemCapabilities, InitializeRequest,
    KillTerminalRequest, KillTerminalResponse, LoadSessionRequest, NewSessionRequest,
    PermissionOptionKind, PromptRequest, ReadTextFileRequest, ReadTextFileResponse,
    ReleaseTerminalRequest, ReleaseTerminalResponse, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, SelectedPermissionOutcome,
    SessionNotification, SessionUpdate, TerminalExitStatus, TerminalId, TerminalOutputRequest,
    TerminalOutputResponse, TextContent, WaitForTerminalExitRequest, WaitForTerminalExitResponse,
    WriteTextFileRequest, WriteTextFileResponse,
};
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, Client, Error, ErrorCode};
use chrono::Utc;
use gugu_core::audit::{AuditEntry, AuditStore, AuthKind};
use gugu_core::config::{AgentConfig, AgentEntry, AgentPolicy, LOCAL_NODE_NAME};
use gugu_core::fs::Scope;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot};

use super::capability::{Capability, Target};
use super::policy::{decide, Verdict};
use super::session::{
    new_session_id, Event, EventRecord, SessionMeta, SessionStatus, SessionStore, DEFAULT_EVENTS,
};
use super::terminal::{TerminalSpec, TerminalTable};
use crate::nodes::NodeRegistry;

/// 事件广播的缓冲区；面板断线重连期间的事件不会超过这个量级。
const EVENT_BUFFER: usize = 512;
/// 面板操作命令的队列长度；一轮提示在跑时只允许排一条取消。
const COMMAND_BUFFER: usize = 8;

/// 面板创建会话的请求。
#[derive(Debug, Clone, Deserialize)]
pub struct CreateRequest {
    pub agent: String,
    /// `local` 或从节点标识；缺省用本机。
    #[serde(default)]
    pub node: Option<String>,
    /// 工作目录；缺省用 agent 定义里的 `cwd`。
    #[serde(default)]
    pub cwd: Option<String>,
    pub policy: AgentPolicy,
    #[serde(default)]
    pub title: Option<String>,
}

/// 一轮提示的结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptResult {
    /// 协议里的停止原因，如 `end_turn`、`cancelled`。
    pub stop_reason: String,
    pub elapsed_ms: u64,
}

/// 面板上的 agent 定义；环境变量只给键名，不回传值。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentView {
    pub name: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env_keys: Vec<String>,
}

/// 会话详情：元信息加最近的事件。
#[derive(Debug, Serialize, Deserialize)]
pub struct SessionDetail {
    pub meta: SessionMeta,
    pub events: Vec<EventRecord>,
}

/// 面板下发的命令。
enum Command {
    Prompt {
        text: String,
        reply: oneshot::Sender<Result<PromptResult, String>>,
    },
    Cancel,
    Close,
}

/// 会话共享给连接与请求处理函数的上下文。
pub struct SessionContext {
    pub id: String,
    pub cap: Arc<Capability>,
    events: broadcast::Sender<EventRecord>,
    store: SessionStore,
    audit: Arc<AuditStore>,
    acp_session_id: StdMutex<Option<String>>,
}

impl SessionContext {
    /// 发出一件事：广播给面板，同时追加到磁盘。
    pub fn emit(&self, event: Event) {
        let record = EventRecord {
            at: Utc::now(),
            event,
        };
        let _ = self.events.send(record.clone());
        if let Err(error) = self.store.append(&self.id, &record) {
            tracing::warn!(session = %self.id, %error, "agent 会话事件写入失败");
        }
    }

    /// 记一条审计：会话内的能力裁决与状态变化都要能追溯到具体会话。
    fn audit(&self, action: &str, label: &str, ok: bool, detail: String) {
        self.audit.record(AuditEntry {
            at: Utc::now(),
            action: action.to_string(),
            label: label.to_string(),
            target: Some(self.id.clone()),
            method: "ACP".to_string(),
            path: format!("/api/v1/agent/sessions/{}", self.id),
            status: if ok { 200 } else { 403 },
            ok,
            duration_ms: 0,
            client: "agent".to_string(),
            user_agent: None,
            auth: AuthKind::None,
            detail: if ok { None } else { Some(detail) },
        });
    }

    fn set_acp_session(&self, id: &str) {
        if let Ok(mut slot) = self.acp_session_id.lock() {
            *slot = Some(id.to_string());
        }
    }
}

/// 一个运行中的会话。
pub struct Session {
    pub meta: StdMutex<SessionMeta>,
    pub ctx: Arc<SessionContext>,
    tx: mpsc::Sender<Command>,
}

impl Session {
    /// 订阅事件流；面板的 WebSocket 用它收增量。
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventRecord> {
        self.ctx.events.subscribe()
    }

    fn status(&self) -> SessionStatus {
        lock(&self.meta).status
    }
}

/// agent 功能的总入口：会话表、配置与节点访问。
pub struct AgentRuntime {
    settings: AgentConfig,
    store: SessionStore,
    scope: Scope,
    terminals: Arc<TerminalTable>,
    audit: Arc<AuditStore>,
    nodes: Arc<NodeRegistry>,
    http: reqwest::Client,
    sessions: StdMutex<HashMap<String, Arc<Session>>>,
    seq: AtomicU64,
}

impl AgentRuntime {
    #[must_use]
    pub fn new(
        mut settings: AgentConfig,
        scope: Scope,
        terminals: Arc<TerminalTable>,
        audit: Arc<AuditStore>,
        nodes: Arc<NodeRegistry>,
    ) -> Self {
        let root = settings
            .state_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("agent"));
        settings.state_dir = Some(root.clone());
        let http = nodes.http_client().clone();
        let runtime = Self {
            settings,
            store: SessionStore::new(root),
            scope,
            terminals,
            audit,
            nodes,
            http,
            sessions: StdMutex::new(HashMap::new()),
            seq: AtomicU64::new(1),
        };
        runtime.reconcile_stored();
        runtime
    }

    /// 启动时校正历史会话：守护进程重启后子进程已不在，落盘状态回到已关闭，
    /// 否则列表会显示成还能对话的假象。
    fn reconcile_stored(&self) {
        let Ok(stored) = self.store.load_all() else {
            return;
        };
        for mut meta in stored {
            if meta.status == SessionStatus::Closed {
                continue;
            }
            meta.status = SessionStatus::Closed;
            meta.note = "守护进程重启，连接已断开；续接后才能继续对话".to_string();
            meta.updated_at = Utc::now();
            if let Err(error) = self.store.save_meta(&meta) {
                tracing::warn!(session = %meta.id, %error, "校正历史会话状态失败");
            }
        }
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    #[must_use]
    pub fn settings(&self) -> &AgentConfig {
        &self.settings
    }

    /// 配置里的 agent 定义，按配置顺序。
    #[must_use]
    pub fn agents(&self) -> Vec<AgentView> {
        self.settings
            .agents
            .iter()
            .map(|entry| AgentView {
                name: entry.name.clone(),
                label: entry.display_name().to_string(),
                command: entry.command.clone(),
                args: entry.args.clone(),
                cwd: entry.cwd.as_ref().map(|path| path.display().to_string()),
                env_keys: entry.env.keys().cloned().collect(),
            })
            .collect()
    }

    /// 会话列表：内存里的运行态优先，磁盘上的历史补在后面。
    #[must_use]
    pub fn list(&self) -> Vec<SessionMeta> {
        let mut live: Vec<SessionMeta> = self
            .sessions
            .lock()
            .map(|sessions| {
                sessions
                    .values()
                    .map(|session| lock(&session.meta).clone())
                    .collect()
            })
            .unwrap_or_default();
        let known: Vec<String> = live.iter().map(|meta| meta.id.clone()).collect();
        if let Ok(stored) = self.store.load_all() {
            for meta in stored {
                if !known.contains(&meta.id) {
                    live.push(meta);
                }
            }
        }
        live.sort_by_key(|meta| std::cmp::Reverse(meta.created_at));
        live
    }

    /// 取一个会话的运行态；磁盘上只有历史的会话返回 None。
    #[must_use]
    pub fn session(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().ok()?.get(id).cloned()
    }

    /// 会话元信息：先看运行态，再看磁盘。
    ///
    /// # Errors
    /// 会话不存在时返回原因。
    pub fn meta(&self, id: &str) -> Result<SessionMeta, String> {
        if let Some(session) = self.session(id) {
            let meta = lock(&session.meta).clone();
            return Ok(meta);
        }
        self.stored_meta(id)
    }

    /// 会话详情：元信息加最近 `limit` 条事件。
    ///
    /// # Errors
    /// 会话不存在时返回原因。
    pub fn detail(&self, id: &str, limit: usize) -> Result<SessionDetail, String> {
        let meta = self.meta(id)?;
        let limit = if limit == 0 { DEFAULT_EVENTS } else { limit };
        let events = self.store.read_events(id, limit)?;
        Ok(SessionDetail { meta, events })
    }

    /// 创建会话并启动 agent 子进程。
    ///
    /// # Errors
    /// 功能未启用、定义不存在、档位未开放、节点未知、工作目录越界或会话数超限时返回原因。
    pub async fn create(&self, request: CreateRequest) -> Result<SessionMeta, String> {
        if !self.settings.enabled {
            return Err("agent 功能未启用（daemon.agent.enabled）".to_string());
        }
        let entry = self
            .settings
            .agent(&request.agent)
            .ok_or_else(|| format!("未定义的 agent: {}", request.agent))?
            .clone();
        if !self.settings.allows(request.policy) {
            return Err(format!(
                "权限档位 {} 未在 daemon.agent.allow 中开放",
                request.policy
            ));
        }
        let live = self.live_count();
        if live >= self.settings.max_sessions {
            return Err(format!(
                "同时运行的会话已达上限 {}，先关闭一个再建",
                self.settings.max_sessions
            ));
        }
        let node = request.node.as_deref().unwrap_or(LOCAL_NODE_NAME);
        let (node_label, target) = self.resolve_target(node)?;
        let cwd = self.resolve_cwd(&entry, request.cwd.as_deref(), &target)?;

        let now = Utc::now();
        let meta = SessionMeta {
            id: new_session_id(self.seq.fetch_add(1, Ordering::Relaxed)),
            title: request
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{} · {}", entry.display_name(), short_dir(&cwd))),
            agent: entry.name.clone(),
            agent_label: entry.display_name().to_string(),
            node: target.name().to_string(),
            node_label,
            cwd: path_to_forward_slashes(&cwd),
            policy: request.policy,
            created_at: now,
            updated_at: now,
            status: SessionStatus::Connecting,
            acp_session_id: None,
            loadable: false,
            resumed: false,
            turns: 0,
            note: String::new(),
        };
        self.spawn_session(meta.clone(), entry, target, None)?;
        Ok(meta)
    }

    /// 从磁盘上的历史会话恢复连接；外部 agent 必须声明支持 `session/load`。
    ///
    /// # Errors
    /// 会话不存在、agent 定义已删除、外部 agent 不支持续接或已有运行中的连接时返回原因。
    pub async fn resume(&self, id: &str) -> Result<SessionMeta, String> {
        if !self.settings.enabled {
            return Err("agent 功能未启用（daemon.agent.enabled）".to_string());
        }
        if let Some(session) = self.session(id) {
            let status = session.status();
            if status.is_live() {
                let meta = lock(&session.meta).clone();
                return Ok(meta);
            }
        }
        let mut meta = self.stored_meta(id)?;
        if !meta.loadable {
            return Err(
                "该会话的外部 agent 未声明支持 session/load，无法续接；请新建会话".to_string(),
            );
        }
        let entry = self
            .settings
            .agent(&meta.agent)
            .ok_or_else(|| format!("会话引用的 agent {} 已不在配置里", meta.agent))?
            .clone();
        let (node_label, target) = self.resolve_target(&meta.node)?;
        meta.node_label = node_label;
        meta.resumed = true;
        meta.status = SessionStatus::Connecting;
        meta.updated_at = Utc::now();
        meta.note = String::new();
        let previous = meta.acp_session_id.clone();
        self.spawn_session(meta.clone(), entry, target, previous)?;
        Ok(meta)
    }

    /// 发一轮提示并等它结束。
    ///
    /// # Errors
    /// 会话不在运行态、队列已满、连接断开或超过 `daemon.agent.turn_timeout_secs` 时返回原因。
    pub async fn prompt(&self, id: &str, text: &str) -> Result<PromptResult, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("提示内容为空".to_string());
        }
        let session = self
            .session(id)
            .ok_or_else(|| self.disconnected(id, "发提示"))?;
        match session.status() {
            SessionStatus::Ready => {}
            SessionStatus::Busy => return Err("上一轮还没结束，先等它完成或取消".to_string()),
            status => return Err(format!("会话当前状态是{}，不能发提示", status.label())),
        }
        let (reply, answer) = oneshot::channel();
        session
            .tx
            .send(Command::Prompt {
                text: text.to_string(),
                reply,
            })
            .await
            .map_err(|_| missing(id))?;
        let timeout = Duration::from_secs(self.settings.turn_timeout_secs.max(1));
        match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("agent 连接已关闭，没有拿到这一轮的结果".to_string()),
            Err(_) => {
                let _ = session.tx.try_send(Command::Cancel);
                Err(format!(
                    "一轮提示超过 {} 秒未结束，已向 agent 发出取消",
                    timeout.as_secs()
                ))
            }
        }
    }

    /// 请求取消当前一轮；协议里取消是通知，不保证立刻停下。
    ///
    /// # Errors
    /// 会话不存在或队列已满时返回原因。
    pub fn cancel(&self, id: &str) -> Result<(), String> {
        let session = self
            .session(id)
            .ok_or_else(|| self.disconnected(id, "取消"))?;
        session
            .tx
            .try_send(Command::Cancel)
            .map_err(|_| "取消请求没有排队：会话正忙或已关闭".to_string())
    }

    /// 关闭会话：结束连接与终端，历史保留。
    ///
    /// 没有运行态连接时把盘上的状态落回已关闭，重复关闭是安全的。
    ///
    /// # Errors
    /// 会话不存在时返回原因。
    pub async fn close(&self, id: &str) -> Result<SessionMeta, String> {
        let Some(session) = self.session(id) else {
            let mut meta = self.stored_meta(id)?;
            if meta.status != SessionStatus::Closed {
                meta.status = SessionStatus::Closed;
                meta.note = "已关闭".to_string();
                meta.updated_at = Utc::now();
                self.store.save_meta(&meta)?;
            }
            return Ok(meta);
        };
        let _ = session.tx.try_send(Command::Close);
        session.ctx.cap.close();
        update_status(&session, SessionStatus::Closed, "已关闭");
        session.ctx.audit(
            "agent.session.close",
            "关闭 agent 会话",
            true,
            String::new(),
        );
        let meta = lock(&session.meta).clone();
        Ok(meta)
    }

    /// 关闭并删除会话记录。
    ///
    /// # Errors
    /// 会话不存在或记录删除失败时返回原因。
    pub async fn remove(&self, id: &str) -> Result<(), String> {
        if let Some(session) = self.session(id) {
            let _ = session.tx.try_send(Command::Close);
            session.ctx.cap.close();
            if let Ok(mut sessions) = self.sessions.lock() {
                sessions.remove(id);
            }
        } else {
            // 只剩磁盘记录也要能删：先确认它确实存在，避免误报成功。
            self.stored_meta(id)?;
        }
        self.store.remove(id)
    }

    /// 关闭全部会话，用于守护进程退出。
    pub fn shutdown(&self) {
        if let Ok(sessions) = self.sessions.lock() {
            for session in sessions.values() {
                let _ = session.tx.try_send(Command::Close);
                session.ctx.cap.close();
            }
        }
    }

    fn live_count(&self) -> usize {
        self.sessions
            .lock()
            .map(|sessions| {
                sessions
                    .values()
                    .filter(|session| session.status().is_live())
                    .count()
            })
            .unwrap_or(0)
    }

    fn stored_meta(&self, id: &str) -> Result<SessionMeta, String> {
        self.store
            .load_all()?
            .into_iter()
            .find(|meta| meta.id == id)
            .ok_or_else(|| missing(id))
    }

    /// 会话没有运行态连接时的说法：区分「历史还在、可以先续接」与「记录根本没有」。
    fn disconnected(&self, id: &str, action: &str) -> String {
        match self.stored_meta(id) {
            Ok(meta) if meta.loadable => format!(
                "会话当前{}，需要先续接才能{action}：gugu agent resume {id}",
                meta.status.label()
            ),
            Ok(meta) => format!(
                "会话当前{}，外部 agent 未声明 session/load，无法续接，历史只能查看",
                meta.status.label()
            ),
            Err(_) => missing(id),
        }
    }

    fn resolve_target(&self, name: &str) -> Result<(String, Target), String> {
        if name == LOCAL_NODE_NAME {
            return Ok((self.nodes.local_name().to_string(), Target::Local));
        }
        let node = self
            .nodes
            .remote(name)
            .ok_or_else(|| format!("未知节点: {name}"))?;
        let label = node.display_name().to_string();
        Ok((label, Target::Remote(node)))
    }

    fn resolve_cwd(
        &self,
        entry: &AgentEntry,
        requested: Option<&str>,
        target: &Target,
    ) -> Result<PathBuf, String> {
        let raw: Option<String> = requested
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| entry.cwd.as_ref().map(|path| path.display().to_string()));
        match target {
            Target::Local => {
                let raw = raw.unwrap_or_else(|| self.scope.default_dir().display().to_string());
                let resolved = self
                    .scope
                    .resolve(&raw)
                    .map_err(|error| error.to_string())?;
                if !resolved.is_dir() {
                    return Err(format!("工作目录不是目录: {}", resolved.display()));
                }
                Ok(resolved)
            }
            Target::Remote(node) => {
                let raw = raw.ok_or_else(|| {
                    format!(
                        "在从节点 {} 上开会话必须给出工作目录（cwd），该路径以从节点的文件系统为准",
                        node.name()
                    )
                })?;
                let path = PathBuf::from(&raw);
                if !path.is_absolute() {
                    return Err(format!("从节点的工作目录必须是绝对路径: {raw}"));
                }
                Ok(path)
            }
        }
    }

    fn spawn_session(
        &self,
        meta: SessionMeta,
        entry: AgentEntry,
        target: Target,
        resume_from: Option<String>,
    ) -> Result<(), String> {
        let policy = meta.policy;
        let cwd = PathBuf::from(&meta.cwd);
        let cap = Arc::new(Capability {
            target,
            policy,
            cwd,
            scope: self.scope.clone(),
            terminal_enabled: self.settings.terminal,
            output_limit: self.settings.output_limit,
            turn_timeout: Duration::from_secs(self.settings.turn_timeout_secs.max(1)),
            terminals: Arc::clone(&self.terminals),
            http: self.http.clone(),
        });
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let (tx, rx) = mpsc::channel(COMMAND_BUFFER);
        let ctx = Arc::new(SessionContext {
            id: meta.id.clone(),
            cap,
            events,
            store: self.store.clone(),
            audit: Arc::clone(&self.audit),
            acp_session_id: StdMutex::new(meta.acp_session_id.clone()),
        });
        let session = Arc::new(Session {
            meta: StdMutex::new(meta.clone()),
            ctx,
            tx,
        });
        {
            let mut sessions = self.sessions.lock().map_err(|_| "会话表损坏".to_string())?;
            sessions.insert(meta.id.clone(), Arc::clone(&session));
        }
        if let Err(error) = self.store.save_meta(&meta) {
            tracing::warn!(session = %meta.id, %error, "会话元信息写入失败");
        }
        tokio::spawn(drive(session, entry, resume_from, rx));
        Ok(())
    }
}

fn missing(id: &str) -> String {
    format!("会话 {id} 不存在")
}

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn short_dir(cwd: &Path) -> String {
    cwd.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path_to_forward_slashes(cwd))
}

fn path_to_forward_slashes(path: &Path) -> String {
    gugu_core::config::path_to_forward_slashes(path)
}

/// 更新会话状态并落盘；状态与说明都没变时不重复写。
fn update_status(session: &Session, status: SessionStatus, note: &str) {
    let snapshot = {
        let mut meta = lock(&session.meta);
        if meta.status == status && meta.note == note {
            return;
        }
        meta.status = status;
        meta.note = note.to_string();
        meta.updated_at = Utc::now();
        meta.clone()
    };
    let _ = session.ctx.store.save_meta(&snapshot);
    session.ctx.emit(Event::Status {
        state: status.as_str().to_string(),
        note: note.to_string(),
    });
}

/// 连接的完整生命周期：启动、初始化、建会话或续接、处理命令、收尾。
async fn drive(
    session: Arc<Session>,
    entry: AgentEntry,
    resume_from: Option<String>,
    commands: mpsc::Receiver<Command>,
) {
    let ctx = Arc::clone(&session.ctx);
    let policy = ctx.cap.policy;
    let terminal = policy.allows_terminal() && ctx.cap.terminal_enabled;
    let mut fs = FileSystemCapabilities::new().read_text_file(true);
    if policy.allows_write() {
        fs = fs.write_text_file(true);
    }
    let caps = ClientCapabilities::new().fs(fs).terminal(terminal);

    let mut config = AcpAgentConfig::new(&entry.command)
        .args(entry.args.clone())
        .envs(entry.env.clone());
    let _ = &mut config;
    let agent = AcpAgent::new(config);

    let notif_ctx = Arc::clone(&ctx);
    let perm_ctx = Arc::clone(&ctx);
    let read_ctx = Arc::clone(&ctx);
    let write_ctx = Arc::clone(&ctx);
    let create_ctx = Arc::clone(&ctx);
    let output_ctx = Arc::clone(&ctx);
    let wait_ctx = Arc::clone(&ctx);
    let kill_ctx = Arc::clone(&ctx);
    let release_ctx = Arc::clone(&ctx);

    let drive_session = Arc::clone(&session);
    let result = Client
        .v1()
        .name("gugu-guard")
        .on_receive_notification(
            async move |notification: SessionNotification, _cx| {
                for event in translate(&notification.update) {
                    notif_ctx.emit(event);
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _cx| {
                let verdict = decide(perm_ctx.cap.policy, &perm_ctx.cap.cwd, &request.tool_call);
                let title =
                    request.tool_call.fields.title.clone().unwrap_or_else(|| {
                        request.tool_call.fields.name.clone().unwrap_or_default()
                    });
                let wanted: &[PermissionOptionKind] = if verdict.is_allowed() {
                    &[
                        PermissionOptionKind::AllowOnce,
                        PermissionOptionKind::AllowAlways,
                    ]
                } else {
                    &[
                        PermissionOptionKind::RejectOnce,
                        PermissionOptionKind::RejectAlways,
                    ]
                };
                let picked = wanted.iter().find_map(|kind| {
                    request
                        .options
                        .iter()
                        .find(|option| option.kind == *kind)
                        .map(|option| option.option_id.clone())
                });
                let (decision, reason) = match &verdict {
                    Verdict::Allow => ("allow".to_string(), String::new()),
                    Verdict::Deny(reason) => ("deny".to_string(), reason.clone()),
                };
                perm_ctx.emit(Event::Permission {
                    tool: if title.is_empty() {
                        "未知工具".to_string()
                    } else {
                        title
                    },
                    decision,
                    reason: reason.clone(),
                });
                perm_ctx.audit(
                    "agent.permission",
                    "外部 agent 权限裁决",
                    verdict.is_allowed(),
                    reason,
                );
                match picked {
                    Some(id) => responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
                    )),
                    None => responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    )),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: ReadTextFileRequest, responder, _cx| match read_ctx
                .cap
                .read_text(&request.path, request.line, request.limit)
                .await
            {
                Ok(content) => responder.respond(ReadTextFileResponse::new(content)),
                Err(error) => responder.respond_with_error(acp_error(error)),
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: WriteTextFileRequest, responder, _cx| match write_ctx
                .cap
                .write_text(&request.path, &request.content)
                .await
            {
                Ok(()) => responder.respond(WriteTextFileResponse::new()),
                Err(error) => responder.respond_with_error(acp_error(error)),
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: CreateTerminalRequest, responder, _cx| {
                let cwd = request
                    .cwd
                    .clone()
                    .unwrap_or_else(|| create_ctx.cap.cwd.clone());
                let limit = match request.output_byte_limit {
                    Some(limit) => (limit as usize).min(create_ctx.cap.output_limit),
                    None => create_ctx.cap.output_limit,
                };
                let spec = TerminalSpec {
                    command: request.command.clone(),
                    args: request.args.clone(),
                    env: request
                        .env
                        .iter()
                        .map(|item: &EnvVariable| (item.name.clone(), item.value.clone()))
                        .collect(),
                    cwd,
                };
                match create_ctx.cap.create_terminal(spec).await {
                    Ok(id) => {
                        create_ctx.audit(
                            "agent.terminal",
                            "外部 agent 执行命令",
                            true,
                            create_ctx.cap.output_limit.to_string(),
                        );
                        let _ = limit;
                        responder.respond(CreateTerminalResponse::new(TerminalId::new(id)))
                    }
                    Err(error) => {
                        create_ctx.audit(
                            "agent.terminal",
                            "外部 agent 执行命令",
                            false,
                            error.clone(),
                        );
                        responder.respond_with_error(acp_error(error))
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: TerminalOutputRequest, responder, _cx| match output_ctx
                .cap
                .terminal_output(&request.terminal_id.to_string(), 0)
                .await
            {
                Ok(chunk) => {
                    let mut response = TerminalOutputResponse::new(chunk.text, chunk.truncated);
                    if let Some(code) = chunk.exit_code {
                        response = response.exit_status(exit_status(code));
                    }
                    responder.respond(response)
                }
                Err(error) => responder.respond_with_error(acp_error(error)),
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: WaitForTerminalExitRequest, responder, _cx| {
                let timeout = Duration::from_secs(wait_ctx.cap.turn_timeout.as_secs().max(1));
                match wait_ctx
                    .cap
                    .terminal_wait(&request.terminal_id.to_string(), Some(timeout))
                    .await
                {
                    Ok(Some(code)) => {
                        responder.respond(WaitForTerminalExitResponse::new(exit_status(code)))
                    }
                    Ok(None) => responder.respond_with_error(acp_error(
                        "等待命令退出超时，可先用 terminal/output 取已有输出".to_string(),
                    )),
                    Err(error) => responder.respond_with_error(acp_error(error)),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: KillTerminalRequest, responder, _cx| match kill_ctx
                .cap
                .terminal_kill(&request.terminal_id.to_string())
                .await
            {
                Ok(()) => responder.respond(KillTerminalResponse::new()),
                Err(error) => responder.respond_with_error(acp_error(error)),
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: ReleaseTerminalRequest, responder, _cx| match release_ctx
                .cap
                .terminal_release(&request.terminal_id.to_string())
                .await
            {
                Ok(()) => responder.respond(ReleaseTerminalResponse::new()),
                Err(error) => responder.respond_with_error(acp_error(error)),
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(agent, move |cx| async move {
            run_connection(cx, drive_session, caps, resume_from, commands).await
        })
        .await;

    // 连接结束：正常关闭保持 Closed，异常统一记为 Failed 并说明原因。
    let status = session.status();
    if status.is_live() || status == SessionStatus::Connecting {
        match result {
            Ok(()) => update_status(&session, SessionStatus::Closed, "连接已结束"),
            Err(error) => {
                let message = error.to_string();
                session.ctx.emit(Event::Error {
                    message: message.clone(),
                });
                update_status(&session, SessionStatus::Failed, &message);
            }
        }
    }
    session.ctx.cap.close();
}

/// 连接上的走法：初始化、建会话或续接、进命令循环。
async fn run_connection(
    cx: ConnectionTo<Agent>,
    session: Arc<Session>,
    caps: ClientCapabilities,
    resume_from: Option<String>,
    mut commands: mpsc::Receiver<Command>,
) -> Result<(), Error> {
    let ctx = Arc::clone(&session.ctx);
    let initialize = cx
        .send_request(InitializeRequest::new(ProtocolVersion::V1).client_capabilities(caps))
        .block_task()
        .await;
    let initialize = match initialize {
        Ok(response) => response,
        Err(error) => {
            let message = format!("初始化失败: {error}");
            ctx.emit(Event::Error {
                message: message.clone(),
            });
            update_status(&session, SessionStatus::Failed, &message);
            return Ok(());
        }
    };

    let loadable = initialize.agent_capabilities.load_session;
    {
        let mut meta = lock(&session.meta);
        meta.loadable = loadable;
        meta.updated_at = Utc::now();
        let snapshot = meta.clone();
        drop(meta);
        let _ = ctx.store.save_meta(&snapshot);
    }

    let cwd = ctx.cap.cwd.clone();
    let session_id = match resume_from {
        Some(previous) if loadable => {
            let loaded = cx
                .send_request(LoadSessionRequest::new(previous.clone(), cwd.clone()))
                .block_task()
                .await;
            match loaded {
                Ok(_) => previous,
                Err(error) => {
                    let message = format!("续接会话 {previous} 失败: {error}");
                    ctx.emit(Event::Error {
                        message: message.clone(),
                    });
                    update_status(&session, SessionStatus::Failed, &message);
                    return Ok(());
                }
            }
        }
        _ => {
            let created = cx
                .send_request(NewSessionRequest::new(cwd.clone()))
                .block_task()
                .await;
            match created {
                Ok(response) => response.session_id.to_string(),
                Err(error) => {
                    let message = format!("创建会话失败: {error}");
                    ctx.emit(Event::Error {
                        message: message.clone(),
                    });
                    update_status(&session, SessionStatus::Failed, &message);
                    return Ok(());
                }
            }
        }
    };
    ctx.set_acp_session(&session_id);
    {
        let mut meta = lock(&session.meta);
        meta.acp_session_id = Some(session_id.clone());
        meta.updated_at = Utc::now();
        let snapshot = meta.clone();
        drop(meta);
        let _ = ctx.store.save_meta(&snapshot);
    }
    update_status(&session, SessionStatus::Ready, "");

    while let Some(command) = commands.recv().await {
        match command {
            Command::Prompt { text, reply } => {
                update_status(&session, SessionStatus::Busy, "");
                ctx.emit(Event::UserMessage { text: text.clone() });
                let reply = Arc::new(StdMutex::new(Some(reply)));
                let prompt_cx = cx.clone();
                let prompt_ctx = Arc::clone(&ctx);
                let prompt_session = Arc::clone(&session);
                let prompt_reply = Arc::clone(&reply);
                let acp_id = session_id.clone();
                let started = Instant::now();
                let spawned = cx.spawn(async move {
                    let request = PromptRequest::new(
                        acp_id,
                        vec![ContentBlock::Text(TextContent::new(text))],
                    );
                    let outcome = prompt_cx.send_request(request).block_task().await;
                    let result = match outcome {
                        Ok(response) => {
                            let reason = stop_reason(&response.stop_reason);
                            prompt_ctx.emit(Event::Stop {
                                reason: reason.clone(),
                            });
                            {
                                let mut meta = lock(&prompt_session.meta);
                                meta.turns = meta.turns.saturating_add(1);
                                meta.updated_at = Utc::now();
                                let snapshot = meta.clone();
                                drop(meta);
                                let _ = prompt_ctx.store.save_meta(&snapshot);
                            }
                            Ok(PromptResult {
                                stop_reason: reason,
                                elapsed_ms: u64::try_from(started.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                            })
                        }
                        Err(error) => {
                            let message = format!("这一轮提示失败: {error}");
                            prompt_ctx.emit(Event::Error {
                                message: message.clone(),
                            });
                            Err(message)
                        }
                    };
                    update_status(&prompt_session, SessionStatus::Ready, "");
                    if let Some(reply) = prompt_reply.lock().ok().and_then(|mut slot| slot.take()) {
                        let _ = reply.send(result);
                    }
                    Ok(())
                });
                if let Err(error) = spawned {
                    let message = format!("无法派发这一轮提示: {error}");
                    update_status(&session, SessionStatus::Ready, "");
                    if let Some(reply) = reply.lock().ok().and_then(|mut slot| slot.take()) {
                        let _ = reply.send(Err(message));
                    }
                }
            }
            Command::Cancel => {
                let notification = CancelNotification::new(session_id.clone());
                if let Err(error) = cx.send_notification(notification) {
                    ctx.emit(Event::Error {
                        message: format!("发送取消失败: {error}"),
                    });
                }
            }
            Command::Close => break,
        }
    }

    update_status(&session, SessionStatus::Closed, "已关闭");
    Ok(())
}

fn acp_error(message: String) -> Error {
    Error::new(ErrorCode::INTERNAL_ERROR, message)
}

fn exit_status(code: i32) -> TerminalExitStatus {
    if code < 0 {
        TerminalExitStatus::new().signal("terminated".to_string())
    } else {
        TerminalExitStatus::new().exit_code(u32::try_from(code).unwrap_or(0))
    }
}

fn stop_reason(reason: &agent_client_protocol::v1::schema::StopReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{reason:?}"))
}

/// 把 ACP 的会话通知翻成面板事件。
fn translate(update: &SessionUpdate) -> Vec<Event> {
    match update {
        SessionUpdate::AgentMessageChunk(chunk) => {
            chunk_event(chunk, |text| Event::Message { text })
        }
        SessionUpdate::UserMessageChunk(chunk) => {
            chunk_event(chunk, |text| Event::UserMessage { text })
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            chunk_event(chunk, |text| Event::Thought { text })
        }
        SessionUpdate::ToolCall(call) => vec![Event::Tool {
            id: call.tool_call_id.to_string(),
            title: call.title.clone(),
            kind: kind_text(&call.kind),
            status: status_text(&call.status),
        }],
        SessionUpdate::ToolCallUpdate(update) => vec![Event::Tool {
            id: update.tool_call_id.to_string(),
            title: update.fields.title.clone().unwrap_or_default(),
            kind: update
                .fields
                .kind
                .map_or_else(String::new, |kind| kind_text(&kind)),
            status: update
                .fields
                .status
                .map_or_else(String::new, |status| status_text(&status)),
        }],
        SessionUpdate::Plan(plan) => vec![Event::Plan {
            entries: plan
                .entries
                .iter()
                .map(|entry| entry.content.clone())
                .collect(),
        }],
        _ => Vec::new(),
    }
}

fn chunk_event(chunk: &ContentChunk, wrap: impl Fn(String) -> Event) -> Vec<Event> {
    match &chunk.content {
        ContentBlock::Text(text) if !text.text.is_empty() => vec![wrap(text.text.clone())],
        _ => Vec::new(),
    }
}

fn kind_text(kind: &agent_client_protocol::v1::schema::ToolKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{kind:?}"))
}

fn status_text(status: &agent_client_protocol::v1::schema::ToolCallStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{status:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::session::SessionStore;
    use gugu_core::audit::AuditStore;
    use gugu_core::config::AgentConfig;
    use gugu_core::fs::Scope;

    fn stored_meta(id: &str, status: SessionStatus, loadable: bool) -> SessionMeta {
        let now = Utc::now();
        SessionMeta {
            id: id.to_string(),
            title: "历史会话".to_string(),
            agent: "fake".to_string(),
            agent_label: "假 agent".to_string(),
            node: "local".to_string(),
            node_label: "本机".to_string(),
            cwd: "D:/work".to_string(),
            policy: AgentPolicy::ReadOnly,
            created_at: now,
            updated_at: now,
            status,
            acp_session_id: Some("acp-1".to_string()),
            loadable,
            resumed: false,
            turns: 1,
            note: String::new(),
        }
    }

    /// 造一个只有磁盘记录的运行时；重启后校正逻辑在构造时生效。
    fn runtime_with(root: &Path) -> AgentRuntime {
        let settings = AgentConfig {
            enabled: true,
            state_dir: Some(root.to_path_buf()),
            ..AgentConfig::default()
        };
        AgentRuntime::new(
            settings,
            Scope::new(vec![root.to_path_buf()], true),
            std::sync::Arc::new(TerminalTable::new(64 * 1024)),
            std::sync::Arc::new(AuditStore::disabled()),
            std::sync::Arc::new(NodeRegistry::local_only()),
        )
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "gugu-runtime-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).expect("建临时目录");
        root
    }

    #[test]
    fn a_restart_turns_stored_live_sessions_into_closed() {
        let root = temp_root("reconcile");
        let store = SessionStore::new(root.clone());
        store
            .save_meta(&stored_meta("s-1", SessionStatus::Ready, true))
            .expect("写会话");

        let runtime = runtime_with(&root);
        let meta = runtime.meta("s-1").expect("读会话");
        assert_eq!(meta.status, SessionStatus::Closed, "重启后不该还是就绪");
        assert!(meta.note.contains("重启"), "备注要说明原因: {}", meta.note);
        assert!(runtime.session("s-1").is_none(), "重启后没有运行态连接");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stored_session_can_be_closed_and_removed() {
        let root = temp_root("stored");
        let store = SessionStore::new(root.clone());
        store
            .save_meta(&stored_meta("s-2", SessionStatus::Closed, true))
            .expect("写会话");
        let runtime = runtime_with(&root);

        let meta = run_async(runtime.close("s-2")).expect("关闭历史会话");
        assert_eq!(meta.status, SessionStatus::Closed);
        run_async(runtime.remove("s-2")).expect("删除历史会话");
        assert!(runtime.meta("s-2").is_err(), "删除后不该还能读到");

        let error = run_async(runtime.remove("s-404")).expect_err("不存在的会话要报错");
        assert!(error.contains("s-404"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prompting_a_closed_session_points_at_resume() {
        let root = temp_root("closed");
        let store = SessionStore::new(root.clone());
        store
            .save_meta(&stored_meta("s-3", SessionStatus::Closed, true))
            .expect("写会话");
        store
            .save_meta(&stored_meta("s-4", SessionStatus::Closed, false))
            .expect("写会话");
        let runtime = runtime_with(&root);

        let can_resume = run_async(runtime.prompt("s-3", "继续")).expect_err("已关闭要拒绝");
        assert!(can_resume.contains("续接"), "{can_resume}");
        assert!(can_resume.contains("resume"), "{can_resume}");

        let cannot_resume = run_async(runtime.prompt("s-4", "继续")).expect_err("不支持续接要拒绝");
        assert!(cannot_resume.contains("session/load"), "{cannot_resume}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 测试里用独立运行时驱动一次异步调用，避免与外部运行时嵌套。
    fn run_async<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("建运行时")
            .block_on(future)
    }
}
