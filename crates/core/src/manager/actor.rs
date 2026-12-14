//! Actor 主循环与命令处理：每个写操作如何落到 `State` 上。

use std::sync::Arc;

use crate::config::{AppConfig, ProcessConfig};
use crate::error::{GuguError, Result};
use crate::logs::{LogQuery, LogSearchReport, SearchOptions};
use crate::process::{LogEntry, ManagedProcess};
use tokio::sync::{broadcast, mpsc, watch};

use super::monitor::run_monitor_cycle;
use super::state::State;
use super::{Command, ProcessSnapshot};

pub(super) async fn actor_loop(
    mut state: State,
    mut cmd_rx: mpsc::Receiver<Command>,
    snap_tx: watch::Sender<ProcessSnapshot>,
) {
    let mut monitor_interval = tokio::time::interval(std::time::Duration::from_secs(2));

    loop {
        tokio::select! {
            biased;

            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Command::Shutdown => {
                        state.stop_all().await;
                        break;
                    }
                    c => handle(&mut state, &snap_tx, c).await,
                }
            }

            _ = monitor_interval.tick() => {
                run_monitor_cycle(&mut state).await;
                broadcast(&state, &snap_tx);
            }
        }
    }

    tracing::info!("进程管理器 actor 已停止");
}

fn broadcast(state: &State, snap_tx: &watch::Sender<ProcessSnapshot>) {
    let _ = snap_tx.send(state.snapshot());
}

pub(super) async fn handle(
    state: &mut State,
    snap_tx: &watch::Sender<ProcessSnapshot>,
    cmd: Command,
) {
    match cmd {
        Command::StartProcess { name, reply } => {
            let _ = reply.send(do_start(state, &name).await);
            broadcast(state, snap_tx);
        }
        Command::StopProcess { name, reply } => {
            let _ = reply.send(do_stop(state, &name).await);
            broadcast(state, snap_tx);
        }
        Command::RestartProcess { name, reply } => {
            let _ = reply.send(do_restart(state, &name).await);
            broadcast(state, snap_tx);
        }
        Command::CheckHealth { name, reply } => {
            let _ = reply.send(do_check_health(state, &name).await);
            broadcast(state, snap_tx);
        }
        Command::AddProcess {
            name,
            config,
            start_now,
            reply,
        } => {
            let _ = reply.send(do_add(state, name, config, start_now).await);
            broadcast(state, snap_tx);
        }
        Command::UpdateProcess {
            name,
            config,
            new_name,
            force_restart,
            reply,
        } => {
            let _ = reply.send(do_update(state, &name, config, new_name, force_restart).await);
            broadcast(state, snap_tx);
        }
        Command::RemoveProcess { name, reply } => {
            let _ = reply.send(do_remove(state, &name).await);
            broadcast(state, snap_tx);
        }
        Command::ClearLogs { name, reply } => {
            let _ = reply.send(do_clear_logs(state, &name).await);
        }
        Command::ReloadConfig { config, reply } => {
            let _ = reply.send(do_reload(state, &config).await);
            broadcast(state, snap_tx);
        }
        Command::ReloadFromFile { reply } => {
            let _ = reply.send(do_reload_from_file(state).await);
            broadcast(state, snap_tx);
        }
        Command::GetProcessConfig { name, reply } => {
            // 返回配置声明式视图 (相对路径)，与 gugu.toml 磁盘内容一致：
            // WebUI 编辑对话框据此回填，保存时原样回传，不再泄漏解析后的绝对路径。
            let cfg = state
                .processes
                .get(&name)
                .map(|p| state.declared_paths(p.config()));
            let _ = reply.send(Ok(cfg));
        }
        Command::GetProcessLogs { name, query, reply } => {
            let _ = reply.send(do_get_logs(state, &name, &query).await);
        }
        Command::SearchLogs {
            name,
            query,
            budget_bytes,
            reply,
        } => {
            let _ = reply.send(do_search_logs(state, &name, &query, budget_bytes).await);
        }
        Command::SubscribeLogs { name, reply } => {
            let _ = reply.send(do_subscribe(state, &name));
        }
        Command::Shutdown => unreachable!(),
    }
}

// ── 具体操作 ─────────────────────────────────────────────────

fn get_proc<'a>(state: &'a mut State, name: &str) -> Result<&'a mut ManagedProcess> {
    state
        .processes
        .get_mut(name)
        .ok_or_else(|| GuguError::ProcessNotFound(name.to_string()))
}

async fn do_start(state: &mut State, name: &str) -> Result<()> {
    let proc = get_proc(state, name)?;
    proc.reset_crash_restart_count();
    proc.start().await
}

async fn do_stop(state: &mut State, name: &str) -> Result<()> {
    get_proc(state, name)?.stop().await
}

async fn do_restart(state: &mut State, name: &str) -> Result<()> {
    get_proc(state, name)?.restart().await
}

async fn do_check_health(state: &mut State, name: &str) -> Result<bool> {
    let hc = {
        let proc = get_proc(state, name)?;
        proc.config()
            .health_check
            .clone()
            .ok_or_else(|| GuguError::ConfigError("该进程未配置健康检查".into()))?
    };
    let healthy = crate::health::check_health(&hc).await;
    if let Some(proc) = state.processes.get_mut(name) {
        proc.set_healthy(Some(healthy));
    }
    Ok(healthy)
}

async fn do_add(
    state: &mut State,
    name: String,
    config: ProcessConfig,
    start_now: bool,
) -> Result<()> {
    crate::config::validate_process_name(&name)?;
    if state.processes.contains_key(&name) {
        return Err(GuguError::ConfigError(format!("进程 '{name}' 已存在")));
    }
    config.validate()?;
    let mut proc = ManagedProcess::new(name.clone(), config)
        .with_history(Arc::clone(&state.history))
        .with_cgroup_base(state.cgroup_base.clone());
    if start_now {
        proc.start().await?;
    }
    state.processes.insert(name.clone(), proc);
    tracing::info!("[{}] 进程配置已添加", name);
    state.save_config()
}

async fn do_update(
    state: &mut State,
    name: &str,
    config: ProcessConfig,
    new_name: Option<String>,
    force_restart: bool,
) -> Result<()> {
    if !state.processes.contains_key(name) {
        return Err(GuguError::ProcessNotFound(name.to_string()));
    }
    config.validate()?;
    // 改名冲突与非法名称必须在停进程之前判断：先停后查会把旧进程白白停掉。
    if let Some(new) = new_name.as_deref() {
        crate::config::validate_process_name(new)?;
        if new != name && state.processes.contains_key(new) {
            return Err(GuguError::ConfigError(format!("进程 '{new}' 已存在")));
        }
    }

    let was_running = state.processes[name].is_running();
    let needs_restart = force_restart || !state.processes[name].config().runtime_fields_eq(&config);

    if needs_restart && was_running {
        // SAFETY: 上方已验证 name 存在于 processes
        state
            .processes
            .get_mut(name)
            .expect("已验证存在")
            .stop()
            .await?;
    }
    // SAFETY: 同上
    state
        .processes
        .get_mut(name)
        .expect("已验证存在")
        .set_config(config);

    let target = match new_name {
        Some(new) if new != name => {
            // SAFETY: name 已验证存在，且 new 不冲突
            let mut proc = state.processes.remove(name).expect("已验证存在");
            proc.rename(new.clone());
            state.processes.insert(new.clone(), proc);
            // 历史跟着改名走，否则改名后可用率与指标序列都断档
            state.history.rename(name, &new);
            tracing::info!("[{}] 进程已改名为 [{}]", name, new);
            new
        }
        _ => name.to_string(),
    };

    // 先落盘再拉起：启动失败时配置文件仍是新的，用户修好命令后再点一次重启即可。
    state.save_config()?;
    if needs_restart && was_running {
        if let Some(proc) = state.processes.get_mut(&target) {
            proc.start().await?;
        }
    }
    tracing::info!("[{}] 进程配置已更新", target);
    Ok(())
}

async fn do_remove(state: &mut State, name: &str) -> Result<()> {
    let Some(proc) = state.processes.get_mut(name) else {
        return Err(GuguError::ProcessNotFound(name.to_string()));
    };
    if proc.is_running() {
        proc.stop().await?;
    }
    state.processes.remove(name);
    state.history.forget(name);
    tracing::info!("[{}] 进程已移除", name);
    state.save_config()
}

async fn do_clear_logs(state: &mut State, name: &str) -> Result<()> {
    get_proc(state, name)?.clear_logs().await;
    Ok(())
}

async fn do_get_logs(state: &mut State, name: &str, query: &LogQuery) -> Result<Vec<LogEntry>> {
    let proc = state
        .processes
        .get(name)
        .ok_or_else(|| GuguError::ProcessNotFound(name.to_string()))?;
    Ok(proc.logs(query).await)
}

async fn do_search_logs(
    state: &State,
    name: &str,
    query: &LogQuery,
    budget_bytes: u64,
) -> Result<LogSearchReport> {
    let proc = state
        .processes
        .get(name)
        .ok_or_else(|| GuguError::ProcessNotFound(name.to_string()))?;
    let files = proc.log_files();
    if files.is_empty() {
        return Err(GuguError::ConfigError(format!(
            "[{name}] 未配置 stdout_log / stderr_log，没有可检索的历史日志文件"
        )));
    }
    if !files
        .iter()
        .any(|(_, path)| crate::logs::log_file_exists(path))
    {
        return Err(GuguError::ConfigError(format!(
            "[{name}] 日志文件尚未生成（进程还没输出过内容）"
        )));
    }
    let format = proc.config().log_format;
    let encoding = proc.config().encoding;
    let options = SearchOptions::new(budget_bytes, query.limit);
    let query = query.clone();
    // 读文件是同步 I/O：挪到阻塞线程池，别把 tokio 工作线程占住。
    let report = tokio::task::spawn_blocking(move || {
        crate::logs::search_files(&files, format, encoding, &query, options)
    })
    .await
    .map_err(|e| GuguError::ConfigError(format!("日志检索任务失败: {e}")))?;
    Ok(report)
}

fn do_subscribe(state: &State, name: &str) -> Result<broadcast::Receiver<LogEntry>> {
    let proc = state
        .processes
        .get(name)
        .ok_or_else(|| GuguError::ProcessNotFound(name.to_string()))?;
    Ok(proc.subscribe_logs())
}

async fn do_reload(state: &mut State, new_config: &AppConfig) -> Result<()> {
    // 先算出启动顺序再动任何状态：循环依赖要在应用配置之前失败，
    // 否则进程已经被停掉/移除，错误返回后运行态却只改了一半。
    let order = crate::manager::topological_sort(&new_config.processes)?;

    state.daemon_config = new_config.daemon.clone();
    state.nodes = new_config.nodes.clone();

    let (config_dir, log_base) = State::bases(new_config, state.config_path.as_deref());
    state.config_dir = config_dir.clone();
    state.log_base = log_base.clone();
    state.cgroup_base = State::cgroup_base(new_config, &config_dir);

    let to_remove: Vec<String> = state
        .processes
        .keys()
        .filter(|k| !new_config.processes.contains_key(*k))
        .cloned()
        .collect();
    for name in &to_remove {
        if let Some(proc) = state.processes.get_mut(name) {
            if proc.is_running() {
                if let Err(error) = proc.stop().await {
                    tracing::error!("[{}] 停止失败，仍按新配置移除: {}", name, error);
                }
            }
        }
        state.processes.remove(name);
        state.history.forget(name);
        tracing::info!("[{}] 进程已移除 (配置重载)", name);
    }

    // 先把配置全部换掉、新进程全部插入，再按拓扑序启动。原实现按 HashMap 顺序
    // 边插入边启动，依赖的下游可能先于上游启动，`depends_on` 等于没生效。
    let mut added: Vec<String> = Vec::new();
    let mut to_restart: Vec<String> = Vec::new();
    for (name, config) in &new_config.processes {
        if let Err(e) = config.validate() {
            tracing::warn!("[{}] 配置验证失败，跳过: {}", name, e);
            continue;
        }
        let resolved = State::resolve_paths(config, &config_dir, &log_base);
        if let Some(proc) = state.processes.get_mut(name) {
            let was_running = proc.is_running();
            let needs_restart = was_running && !proc.config().runtime_fields_eq(&resolved);
            proc.set_config(resolved);
            if needs_restart {
                to_restart.push(name.clone());
                tracing::info!("[{}] 配置已更新，重启后生效 (配置重载)", name);
            } else {
                tracing::info!("[{}] 配置已更新 (配置重载)", name);
            }
        } else {
            let proc = ManagedProcess::new(name.clone(), resolved)
                .with_history(Arc::clone(&state.history))
                .with_cgroup_base(state.cgroup_base.clone());
            state.processes.insert(name.clone(), proc);
            added.push(name.clone());
            tracing::info!("[{}] 新进程已添加 (配置重载)", name);
        }
    }

    // 需要重启的进程先全部停掉，再按依赖顺序拉起：让下游等到上游就绪，
    // 与首次启动的时序保持一致。
    for name in &to_restart {
        if let Some(proc) = state.processes.get_mut(name) {
            if proc.is_running() {
                if let Err(error) = proc.stop().await {
                    tracing::error!("[{}] 热重载停止失败，保持停止状态: {}", name, error);
                }
            }
        }
    }

    for name in order {
        let force = to_restart.contains(&name);
        if !force && !added.contains(&name) {
            continue;
        }
        if let Some(result) = state.start_in_order(&name, force).await {
            match result {
                Ok(()) => tracing::info!("[{}] 已按新配置启动 (配置重载)", name),
                Err(error) => tracing::error!("[{}] 热重载启动失败: {}", name, error),
            }
        }
    }
    Ok(())
}

async fn do_reload_from_file(state: &mut State) -> Result<()> {
    let path = state
        .config_path
        .clone()
        .ok_or_else(|| GuguError::Internal("未配置配置文件路径".into()))?;
    let config = AppConfig::load(&path)?;
    config.warn_unknown_keys();
    // 与保存、重启同一道门槛：磁盘上的配置起不来时不要半套应用，运行中的进程
    // 会处于新旧配置混合的状态。未知键只是告警，不算在内。
    let problems = config.blocking_problems();
    if !problems.is_empty() {
        return Err(GuguError::ConfigInvalid(format!(
            "配置文件有 {} 处问题，未应用：{}",
            problems.len(),
            problems.join("；")
        )));
    }
    do_reload(state, &config).await
}
