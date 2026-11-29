//! 端到端验证：真的起一个 ACP agent 子进程，走完初始化、建会话、提示、
//! 文件读取与写入、终端执行与权限裁决。
//!
//! 本机没有装任何 ACP 适配器，所以假 agent 就是本测试可执行文件自己：
//! 带 `--fake-agent` 启动时扮演 agent，否则跑断言。测试目标因此设为
//! `harness = false`，由 `main` 决定扮演哪一侧。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, ContentBlock, ContentChunk, CreateTerminalRequest, InitializeRequest,
    InitializeResponse, LoadSessionRequest, LoadSessionResponse, NewSessionRequest,
    NewSessionResponse, PermissionOption, PermissionOptionKind, PromptRequest, PromptResponse,
    ReadTextFileRequest, RequestPermissionOutcome, RequestPermissionRequest, SessionNotification,
    SessionUpdate, StopReason, TerminalId, TerminalOutputRequest, TextContent, ToolCallId,
    ToolCallLocation, ToolCallUpdate, ToolCallUpdateFields, ToolKind, WaitForTerminalExitRequest,
    WriteTextFileRequest,
};
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::{Agent, Client, Stdio};
use gugu_core::audit::AuditStore;
use gugu_core::config::{AgentConfig, AgentEntry, AgentPolicy};
use gugu_core::fs::Scope;
use gugu_server::agent::runtime::{AgentRuntime, CreateRequest};
use gugu_server::agent::session::SessionStatus;
use gugu_server::agent::{Event, TerminalTable};
use gugu_server::nodes::NodeRegistry;

fn main() {
    if std::env::args().any(|arg| arg == "--fake-agent") {
        run_fake_agent();
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("建 tokio 运行时");
    let mut failures = 0;
    failures += runtime.block_on(read_only_session_reads_but_is_refused_writes());
    failures += runtime.block_on(workspace_session_reads_writes_and_runs_commands());
    failures += runtime.block_on(a_closed_session_resumes_through_session_load());
    if failures == 0 {
        println!("全部通过");
    } else {
        eprintln!("{failures} 项失败");
        std::process::exit(1);
    }
}

// ── 夹具 ────────────────────────────────────────────────

struct Fixture {
    root: PathBuf,
    work: PathBuf,
    notes: PathBuf,
    settings: AgentConfig,
}

fn fixture(policy: AgentPolicy) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "gugu-acp-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    let work = root.join("work");
    std::fs::create_dir_all(&work).expect("建工作目录");
    let notes = work.join("notes.txt");
    std::fs::write(&notes, "第一行\n第二行\n第三行\n").expect("写样本文件");

    let exe = std::env::current_exe().expect("取测试可执行文件");
    let mut env = BTreeMap::new();
    env.insert("GUGU_FAKE_FILE".to_string(), display(&notes));
    env.insert("GUGU_FAKE_EDIT".to_string(), display(&notes));
    env.insert("GUGU_FAKE_POLICY".to_string(), policy.as_str().to_string());

    let settings = AgentConfig {
        enabled: true,
        state_dir: Some(root.join("agent")),
        max_sessions: 4,
        turn_timeout_secs: 30,
        output_limit: 64 * 1024,
        allow: vec![AgentPolicy::ReadOnly, AgentPolicy::Workspace],
        terminal: true,
        agents: vec![AgentEntry {
            name: "fake".to_string(),
            label: Some("假 agent".to_string()),
            command: exe.display().to_string(),
            args: vec!["--fake-agent".to_string()],
            env,
            cwd: Some(work.clone()),
        }],
    };
    Fixture {
        root,
        work,
        notes,
        settings,
    }
}

fn runtime_for(fixture: &Fixture) -> AgentRuntime {
    AgentRuntime::new(
        fixture.settings.clone(),
        Scope::new(vec![fixture.root.clone()], true),
        std::sync::Arc::new(TerminalTable::new(64 * 1024)),
        std::sync::Arc::new(AuditStore::disabled()),
        std::sync::Arc::new(NodeRegistry::local_only()),
    )
}

async fn create(
    runtime: &AgentRuntime,
    fixture: &Fixture,
    policy: AgentPolicy,
) -> Result<String, String> {
    let request = CreateRequest {
        agent: "fake".to_string(),
        node: None,
        cwd: Some(display(&fixture.work)),
        policy,
        title: Some(format!("{policy} 会话")),
    };
    runtime.create(request).await.map(|meta| meta.id)
}

async fn wait_ready(runtime: &AgentRuntime, id: &str, what: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        match runtime.meta(id) {
            Ok(meta) => match meta.status {
                SessionStatus::Ready => return true,
                SessionStatus::Failed => {
                    eprintln!("{what}: 会话启动失败: {}", meta.note);
                    return false;
                }
                _ => {}
            },
            Err(error) => {
                eprintln!("{what}: 读会话失败: {error}");
                return false;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("{what}: 等会话就绪超时");
    false
}

fn events_of(runtime: &AgentRuntime, id: &str) -> Vec<Event> {
    runtime
        .detail(id, 500)
        .map(|detail| {
            detail
                .events
                .into_iter()
                .map(|record| record.event)
                .collect()
        })
        .unwrap_or_default()
}

fn messages(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Message { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

fn permission_decisions(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Permission { decision, .. } => Some(decision.clone()),
            _ => None,
        })
        .collect()
}

// ── 用例 ────────────────────────────────────────────────

async fn read_only_session_reads_but_is_refused_writes() -> u32 {
    let fixture = fixture(AgentPolicy::ReadOnly);
    let runtime = runtime_for(&fixture);
    let mut failures = 0;

    let id = match create(&runtime, &fixture, AgentPolicy::ReadOnly).await {
        Ok(id) => id,
        Err(error) => {
            eprintln!("只读会话: 创建失败: {error}");
            return 1;
        }
    };
    if !wait_ready(&runtime, &id, "只读会话").await {
        failures += 1;
    }
    match runtime.prompt(&id, "看一下 notes.txt").await {
        Ok(result) => {
            if result.stop_reason != "end_turn" {
                eprintln!("只读会话: 停止原因是 {}", result.stop_reason);
                failures += 1;
            }
            let events = events_of(&runtime, &id);
            let text = messages(&events);
            if !text.contains("第二行") {
                eprintln!("只读会话: 没有读到文件内容，回复是 {text:?}");
                failures += 1;
            }
            let decisions = permission_decisions(&events);
            if decisions != ["deny"] {
                eprintln!("只读会话: 写权限请求应被拒绝，实际 {decisions:?}");
                failures += 1;
            }
            if text.contains("已写入") {
                eprintln!("只读会话: 文件被写入了，回复是 {text:?}");
                failures += 1;
            }
        }
        Err(error) => {
            eprintln!("只读会话: 提示失败: {error}");
            failures += 1;
        }
    }
    // 只读档下命令执行被拒绝，文件内容保持原样。
    let content = std::fs::read_to_string(&fixture.notes).unwrap_or_default();
    if content != "第一行\n第二行\n第三行\n" {
        eprintln!("只读会话: 文件被改动: {content:?}");
        failures += 1;
    }
    if let Ok(meta) = runtime.meta(&id) {
        if meta.turns != 1 {
            eprintln!("只读会话: 轮数应记为 1，实际 {}", meta.turns);
            failures += 1;
        }
        if meta.acp_session_id.is_none() {
            eprintln!("只读会话: 没有记下外部会话标识");
            failures += 1;
        }
        if !meta.loadable {
            eprintln!("只读会话: 没有记下 session/load 能力");
            failures += 1;
        }
    }
    let _ = runtime.close(&id).await;
    let _ = std::fs::remove_dir_all(&fixture.root);
    if failures == 0 {
        println!("PASS 只读会话可读文件，写入被拒绝");
    }
    failures
}

async fn workspace_session_reads_writes_and_runs_commands() -> u32 {
    let fixture = fixture(AgentPolicy::Workspace);
    let runtime = runtime_for(&fixture);
    let mut failures = 0;

    let id = match create(&runtime, &fixture, AgentPolicy::Workspace).await {
        Ok(id) => id,
        Err(error) => {
            eprintln!("工作区会话: 创建失败: {error}");
            return 1;
        }
    };
    if !wait_ready(&runtime, &id, "工作区会话").await {
        failures += 1;
    }
    match runtime.prompt(&id, "改一下 notes.txt 并跑条命令").await {
        Ok(result) => {
            if result.stop_reason != "end_turn" {
                eprintln!("工作区会话: 停止原因是 {}", result.stop_reason);
                failures += 1;
            }
        }
        Err(error) => {
            eprintln!("工作区会话: 提示失败: {error}");
            failures += 1;
        }
    }
    let events = events_of(&runtime, &id);
    let text = messages(&events);
    if permission_decisions(&events) != ["allow"] {
        eprintln!("工作区会话: 工作目录内的写权限应被放行 {events:?}");
        failures += 1;
    }
    if !text.contains("已写入") {
        eprintln!("工作区会话: 写文件没有成功，回复是 {text:?}");
        failures += 1;
    }
    let content = std::fs::read_to_string(&fixture.notes).unwrap_or_default();
    if !content.contains("已改") {
        eprintln!("工作区会话: 文件内容没有更新: {content:?}");
        failures += 1;
    }
    if !text.contains("命令输出") {
        eprintln!("工作区会话: 没有拿到终端输出，回复是 {text:?}");
        failures += 1;
    }
    let _ = runtime.close(&id).await;
    let _ = std::fs::remove_dir_all(&fixture.root);
    if failures == 0 {
        println!("PASS 工作区会话读写文件并执行命令");
    }
    failures
}

/// 关闭后经 `session/load` 续接：历史留在盘上，续接的会话能接着对话。
async fn a_closed_session_resumes_through_session_load() -> u32 {
    let fixture = fixture(AgentPolicy::Workspace);
    let runtime = runtime_for(&fixture);
    let mut failures = 0;

    let id = match create(&runtime, &fixture, AgentPolicy::Workspace).await {
        Ok(id) => id,
        Err(error) => {
            eprintln!("续接会话: 创建失败: {error}");
            return 1;
        }
    };
    if !wait_ready(&runtime, &id, "续接会话").await {
        failures += 1;
    }
    if let Err(error) = runtime.prompt(&id, "第一轮").await {
        eprintln!("续接会话: 第一轮失败: {error}");
        failures += 1;
    }
    if let Err(error) = runtime.close(&id).await {
        eprintln!("续接会话: 关闭失败: {error}");
        failures += 1;
    }
    match runtime.resume(&id).await {
        Ok(_) => {}
        Err(error) => {
            eprintln!("续接会话: 续接失败: {error}");
            return failures + 1;
        }
    }
    if !wait_ready(&runtime, &id, "续接会话").await {
        failures += 1;
    }
    match runtime.meta(&id) {
        Ok(meta) => {
            if !meta.resumed {
                eprintln!("续接会话: 没有记下续接标记 {meta:?}");
                failures += 1;
            }
            if meta.turns != 1 {
                eprintln!("续接会话: 轮数应保持 1，实际 {}", meta.turns);
                failures += 1;
            }
        }
        Err(error) => {
            eprintln!("续接会话: 读会话失败: {error}");
            failures += 1;
        }
    }
    match runtime.prompt(&id, "第二轮").await {
        Ok(result) => {
            if result.stop_reason != "end_turn" {
                eprintln!("续接会话: 停止原因是 {}", result.stop_reason);
                failures += 1;
            }
        }
        Err(error) => {
            eprintln!("续接会话: 续接后提示失败: {error}");
            failures += 1;
        }
    }
    let events = events_of(&runtime, &id);
    let text = messages(&events);
    if !text.contains("先看一眼文件。") {
        eprintln!("续接会话: 续接后的回复不完整，事件是 {events:?}");
        failures += 1;
    }
    if permission_decisions(&events).last().map(String::as_str) != Some("allow") {
        eprintln!("续接会话: 续接后应继续按工作区档放行 {events:?}");
        failures += 1;
    }
    if !text.contains("命令输出") {
        eprintln!("续接会话: 续接后没有拿到终端输出，回复是 {text:?}");
        failures += 1;
    }
    if let Ok(meta) = runtime.meta(&id) {
        if meta.turns != 2 {
            eprintln!("续接会话: 两轮之后轮数是 {}", meta.turns);
            failures += 1;
        }
    }
    let _ = runtime.close(&id).await;
    let _ = std::fs::remove_dir_all(&fixture.root);
    if failures == 0 {
        println!("PASS 关闭的会话经 session/load 续接后继续对话");
    }
    failures
}

fn display(path: &Path) -> String {
    gugu_core::config::path_to_forward_slashes(path)
}

// ── 假 agent ────────────────────────────────────────────

static SESSION_SEQ: AtomicU32 = AtomicU32::new(1);
static SESSION_CWD: Mutex<Option<PathBuf>> = Mutex::new(None);

fn run_fake_agent() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("建 agent 运行时");
    runtime.block_on(async {
        Agent
            .v1()
            .name("gugu-fake-agent")
            .on_receive_request(
                async move |_request: InitializeRequest, responder, _cx| {
                    responder.respond(
                        InitializeResponse::new(ProtocolVersion::V1)
                            .agent_capabilities(AgentCapabilities::new().load_session(true)),
                    )
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: NewSessionRequest, responder, _cx| {
                    if let Ok(mut slot) = SESSION_CWD.lock() {
                        *slot = Some(request.cwd);
                    }
                    let id = format!("fake-{}", SESSION_SEQ.fetch_add(1, Ordering::Relaxed));
                    responder.respond(NewSessionResponse::new(id))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: PromptRequest, responder, cx: ConnectionTo<Client>| {
                    let session = request.session_id;
                    let driver = cx.clone();
                    cx.spawn(async move {
                        let chunk = |text: String| {
                            SessionNotification::new(
                                session.clone(),
                                SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                    ContentBlock::Text(TextContent::new(text)),
                                )),
                            )
                        };
                        let _ = driver.send_notification(chunk("先看一眼文件。".to_string()));

                        // 读文件：路径与目标都由环境变量给出，避免依赖客户端的工作目录。
                        match driver
                            .send_request(ReadTextFileRequest::new(
                                session.clone(),
                                env_path("GUGU_FAKE_FILE"),
                            ))
                            .block_task()
                            .await
                        {
                            Ok(read) => {
                                let second = read.content.lines().nth(1).unwrap_or("");
                                let _ = driver.send_notification(chunk(format!("读到：{second}")));
                            }
                            Err(error) => {
                                let _ =
                                    driver.send_notification(chunk(format!("读取失败：{error}")));
                            }
                        }

                        // 申请一次写权限：按选项类别挑，不按位置或名字。
                        let target = env_path("GUGU_FAKE_EDIT");
                        let tool = ToolCallUpdate::new(
                            ToolCallId::new("call-1"),
                            ToolCallUpdateFields::new()
                                .kind(ToolKind::Edit)
                                .title("修改 notes.txt")
                                .locations(vec![ToolCallLocation::new(target.clone())]),
                        );
                        let options = vec![
                            PermissionOption::new(
                                "reject-1",
                                "拒绝",
                                PermissionOptionKind::RejectOnce,
                            ),
                            PermissionOption::new(
                                "allow-1",
                                "允许一次",
                                PermissionOptionKind::AllowOnce,
                            ),
                        ];
                        let mut allowed = false;
                        match driver
                            .send_request(RequestPermissionRequest::new(
                                session.clone(),
                                tool,
                                options,
                            ))
                            .block_task()
                            .await
                        {
                            Ok(response) => {
                                if let RequestPermissionOutcome::Selected(selected) =
                                    response.outcome
                                {
                                    allowed = selected.option_id.to_string() == "allow-1";
                                    let _ = driver.send_notification(chunk(format!(
                                        "权限选择：{}",
                                        selected.option_id
                                    )));
                                }
                            }
                            Err(error) => {
                                let _ = driver
                                    .send_notification(chunk(format!("权限请求失败：{error}")));
                            }
                        }

                        if allowed {
                            let content = "第一行\n第二行（已改）\n第三行\n".to_string();
                            match driver
                                .send_request(WriteTextFileRequest::new(
                                    session.clone(),
                                    target.clone(),
                                    content,
                                ))
                                .block_task()
                                .await
                            {
                                Ok(_) => {
                                    let _ = driver.send_notification(chunk("已写入".to_string()));
                                }
                                Err(error) => {
                                    let _ = driver
                                        .send_notification(chunk(format!("写入失败：{error}")));
                                }
                            }
                        }

                        // 跑一条命令：先等它退出，再取输出，避免读到空缓冲。
                        let (command, args) = shell_command();
                        let cwd = SESSION_CWD
                            .lock()
                            .ok()
                            .and_then(|slot| slot.clone())
                            .unwrap_or_else(|| PathBuf::from("."));
                        match driver
                            .send_request(
                                CreateTerminalRequest::new(session.clone(), command)
                                    .args(args)
                                    .cwd(cwd),
                            )
                            .block_task()
                            .await
                        {
                            Ok(created) => {
                                let terminal = TerminalId::new(created.terminal_id.to_string());
                                let _ = driver
                                    .send_request(WaitForTerminalExitRequest::new(
                                        session.clone(),
                                        terminal.clone(),
                                    ))
                                    .block_task()
                                    .await;
                                let text = driver
                                    .send_request(TerminalOutputRequest::new(
                                        session.clone(),
                                        terminal,
                                    ))
                                    .block_task()
                                    .await
                                    .map(|response| response.output)
                                    .unwrap_or_default();
                                let _ = driver
                                    .send_notification(chunk(format!("命令输出：{}", text.trim())));
                            }
                            Err(error) => {
                                let _ =
                                    driver.send_notification(chunk(format!("命令失败：{error}")));
                            }
                        }

                        responder.respond(PromptResponse::new(StopReason::EndTurn))
                    })
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                // 续接：真 agent 在这里回放历史，假 agent 只确认会话仍在。
                async move |request: LoadSessionRequest, responder, _cx| {
                    if let Ok(mut slot) = SESSION_CWD.lock() {
                        *slot = Some(request.cwd);
                    }
                    responder.respond(LoadSessionResponse::new())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_to(Stdio::new())
            .await
            .expect("假 agent 连接失败");
    });
}

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| "notes.txt".to_string()))
}

/// 假 agent 用来取输出的命令：跨平台各一份。
fn shell_command() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        (
            "cmd".to_string(),
            vec!["/C".to_string(), "echo 命令输出".to_string()],
        )
    }
    #[cfg(unix)]
    {
        (
            "sh".to_string(),
            vec!["-c".to_string(), "echo 命令输出".to_string()],
        )
    }
}
