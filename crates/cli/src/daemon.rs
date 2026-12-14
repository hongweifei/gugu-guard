use anyhow::{Context, Result};
use gugu_core::config::AppConfig;
use gugu_server::exposure::Surface;
use std::io::IsTerminal;
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;

pub struct CoreHandles {
    pub shared: gugu_core::manager::SharedManager,
    pub shutdown_tx: tokio::sync::oneshot::Sender<()>,
    pub server_handle: tokio::task::JoinHandle<()>,
    pub pid_path: PathBuf,
    /// 文件日志的非阻塞写线程句柄，随 CoreHandles 存活。
    pub _log_guard: Option<WorkerGuard>,
    /// `POST /api/v1/shutdown` 的停止信号接收端（由 CLI 的信号循环消费）。
    pub api_shutdown_rx: Option<tokio::sync::mpsc::Receiver<()>>,
    /// `POST /api/v1/restart` 的重启信号接收端（由 CLI 的信号循环消费）。
    pub api_restart_rx: Option<tokio::sync::mpsc::Receiver<()>>,
    /// 重启上下文：信号落地后由它在优雅停止之后把进程接回来。
    pub restart: std::sync::Arc<RestartPlan>,
}

/// 重启所需的上下文。
///
/// 面板只表达「要重启」，怎么重启取决于启动形态：手动运行的进程自己拉起继任进程，
/// 服务与 systemd 单元交给各自的管理器。判定放在 CLI 侧，Web 层不感知托管细节。
pub struct RestartPlan {
    host: crate::relaunch::Host,
    config_path: PathBuf,
    log_dir: PathBuf,
    requested: std::sync::atomic::AtomicBool,
}

impl RestartPlan {
    fn new(host: crate::relaunch::Host, config_path: &Path, log_dir: &Path) -> Self {
        Self {
            host,
            config_path: config_path.to_path_buf(),
            log_dir: log_dir.to_path_buf(),
            requested: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// 记下重启请求；重复请求只算一次。
    pub fn request(&self) {
        self.requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.requested.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 拉起继任进程；返回它的进程号。
    fn spawn_successor(&self) -> Result<u32> {
        tracing::info!("重启方式：{}", self.host.describe());
        crate::relaunch::spawn_successor(&self.host, &self.config_path, &self.log_dir)
    }
}

/// 初始化日志：控制台 (仅在终端) + 按天滚动的文件层。
/// 文件层保证服务/计划任务形态下守护进程自身日志有处可查。
fn init_logging(log_base: &Path) -> Option<WorkerGuard> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "gugu_core=info,gugu_server=info,gugu=info".into());

    let built = tracing_appender::rolling::RollingFileAppender::builder()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("gugu-daemon")
        .filename_suffix("log")
        .max_log_files(30)
        .build(log_base);
    let mut worker_guard = None;
    let file_layer = match built {
        Ok(appender) => {
            let (nb, guard) = tracing_appender::non_blocking(appender);
            worker_guard = Some(guard);
            Some(
                tracing_subscriber::fmt::layer()
                    .with_writer(nb)
                    .with_ansi(false),
            )
        }
        Err(e) => {
            eprintln!(
                "初始化文件日志失败 ({}): {e}，仅按现有方式输出",
                log_base.display()
            );
            None
        }
    };
    let console = std::io::stdout()
        .is_terminal()
        .then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stdout));

    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(console);
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        return None;
    }
    worker_guard
}

/// 内置配置模板：首次运行且找不到配置时写入，让配置永远出现在程序旁边。
/// 端口/文件名等从 core 的默认常量拼装，保证「模板即默认值」单一来源。
pub fn default_config_template() -> String {
    format!("\
# 咕咕鸽进程守护 配置文件
# 其中的相对路径 (日志、PID、工作目录) 都相对于本文件所在目录 (即程序目录)，
# 把整个文件夹搬到任何机器、任何位置都不需要改配置。

[daemon]
pid_file = \"{pid}\"
log_dir = \"logs\"
# node_name = \"中心机\"    # 本机在节点表里的显示名；缺省用主机名
# api_key = \"your-secret-key\"
# webhook_url = \"https://oapi.dingtalk.com/robot/send?access_token=xxx\"
# webhook_format = \"dingtalk\"   # dingtalk(钉钉/企微) | feishu | raw

[daemon.web]
addr = \"{addr}\"
port = {port}
# cors_origins = [\"http://localhost:3000\"]
# fs_roots = [\"D:/projects\", \"/srv/apps\"]   # 文件管理白名单；为空表示不限制，配了只放行这些根目录
# fs_write = false   # 文件管理写权限；默认只读，设为 true 才能上传、新建、改名、复制与删除
# config_write = true   # WebUI「设置」保存配置；默认开启。对外监听且没有 api_key 时面板只读
# terminal = false   # 内置终端默认关闭；开启后浏览器里就是一个真实 shell。
                   # 监听非回环地址时必须同时配置 daemon.api_key，否则拒绝启动。

# 版本更新 (可选)。侧栏版本号是入口：检查最新发布、一键下载安装、替换后自动重启。
[daemon.update]
# provider = \"github\"      # github | gitee | manifest (自建 JSON 清单，需 manifest_url)
# auto = \"off\"             # off 关闭 | check 只检查并点亮点标 | install 自动安装并重启
# check_hours = 24          # 自动检查间隔；首次检查在启动 30 秒后
# restart = true            # 替换完成后自动拉起；systemd / Windows 服务托管时设为 false
# keep_backup = true        # 旧二进制保留为 gugu.exe.bak，便于手工回滚

# 多节点 (可选)：在中心节点声明其他机器，WebUI 顶栏即可切换并直接操作它们。
# 从节点只需正常跑 gugu；指向非回环地址时必须填 api_key，否则中心节点拒绝启动。
# [[nodes]]
# name = \"web1\"                 # 节点标识，用作 --node 参数，只能用字母/数字/._-
# label = \"上海 Web\"            # 界面显示名，可省略
# url = \"http://10.0.0.12:9090\"
# api_key = \"从节点的 daemon.api_key\"

# 守护进程自身的运行日志按天写入 log_dir 下的 gugu-daemon.<日期>.log (保留最近 30 份)。
# 操作审计写入 log_dir/audit.jsonl（保留 90 天，只记写操作，GET 不记）。

# 进程可以通过 WebUI 或 gugu add 添加 (会自动写回本文件，注释与相对路径都会保留)，也可以手动在此声明。
# 修改后执行 gugu reload 或重启守护进程生效。示例：

# [processes.my-app]
# command = \"node\"
# args = [\"app.js\"]
# auto_start = true
# auto_restart = true
# max_restarts = 3
# restart_delay_secs = 5
# restart_reset_secs = 60
# shell = false
# max_memory_mb = 512
# max_log_size_mb = 10
# 资源硬限 (Linux 走 cgroup v2，需 root 或已委派的 cgroup 目录；Windows 走 Job Object)：
# cpu_max = \"50%\"          # 占单核 50%；也可写 0.5（核数）或 \"50000 100000\"。Windows 上按整机占比节流
# memory_max = \"512M\"       # Linux 越界整组 OOM，Windows 限制 Job 提交内存，不是重启
# pids_max = \"128\"          # 进程/任务数上限，防 fork 炸弹。Windows 只统计进程
# stdout_log = \"logs/my-app-stdout.log\"
# stderr_log = \"logs/my-app-stderr.log\"

# [processes.my-app.health_check]
# type = \"tcp\"
# port = 8080
# fail_threshold = 3
",
        pid = gugu_core::config::PID_FILE_NAME,
        addr = gugu_core::config::DEFAULT_BIND_ADDR,
        port = gugu_core::config::DEFAULT_PORT,
    )
}

/// 配置文件不存在时，在目标位置生成内置模板。返回是否新建。
///
/// # Errors
/// 创建目录或写入文件失败时返回底层 IO 错误。
pub fn ensure_config_template(path: &Path) -> Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建配置目录失败: {}", parent.display()))?;
    }
    std::fs::write(path, default_config_template())
        .with_context(|| format!("写入配置模板失败: {}", path.display()))?;
    Ok(true)
}

fn pid_path(config: &AppConfig, config_path: &Path) -> PathBuf {
    let config_dir = config_path.parent().unwrap_or(Path::new("."));
    match config.daemon.pid_file {
        Some(ref pid_file) => gugu_core::config::resolve_relative_path(pid_file, config_dir),
        None => config_dir.join(gugu_core::config::PID_FILE_NAME),
    }
}

fn current_pid() -> u32 {
    std::process::id()
}

fn is_pid_running(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output();
        match output {
            Ok(o) => {
                let s = String::from_utf8_lossy(&o.stdout);
                s.contains(&format!("\"{pid}\""))
            }
            Err(_) => false,
        }
    }
    #[cfg(unix)]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
}

fn write_pid_file(path: &Path) -> Result<()> {
    if path.exists() {
        let content = std::fs::read_to_string(path).unwrap_or_default();
        if let Ok(old_pid) = content.trim().parse::<u32>() {
            if old_pid != current_pid() && is_pid_running(old_pid) {
                anyhow::bail!(
                    "另一个守护进程正在运行 (PID: {old_pid})，请先停止它或删除 {}",
                    path.display()
                );
            }
        }
    }
    std::fs::write(path, current_pid().to_string())?;
    tracing::debug!(
        "PID 文件已写入: {} (PID: {})",
        path.display(),
        current_pid()
    );
    Ok(())
}

fn remove_pid_file(path: &Path) {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

pub async fn run_core(
    config_path: &Path,
    cli_api_key: Option<String>,
    host: crate::relaunch::Host,
) -> Result<CoreHandles> {
    let template_created = match ensure_config_template(config_path) {
        Ok(created) => created,
        Err(e) => {
            eprintln!("{e:#}");
            false
        }
    };
    let config = AppConfig::load(config_path).context("加载配置文件失败")?;

    let api_key = cli_api_key
        .or(config.daemon.api_key.clone())
        .or_else(|| std::env::var("GUGU_API_KEY").ok())
        // 空白 Key 等同于没配置，否则「看起来有认证」实际可被空 Key 绕过。
        .filter(|key| !key.trim().is_empty());
    let addr_str = config.server_addr();
    let addr: std::net::SocketAddr = addr_str
        .to_socket_addrs()
        .context(format!("解析地址失败: {addr_str}"))?
        .next()
        .context(format!("地址没有可用结果: {addr_str}"))?;

    // 终端、文件写、Web 服务器写与数据库写都会把系统交给能访问面板的人：对外监听时必须有 Key。
    // 放在日志、PID 与 manager 之前，配置不安全就干净退出，不留下半启动状态。
    for (enabled, surface) in [
        (config.daemon.web.terminal, Surface::Terminal),
        (config.daemon.web.fs_write, Surface::FsWrite),
        (config.daemon.webstack.write, Surface::WebstackWrite),
        (config.daemon.dbstack.write, Surface::DbstackWrite),
        (
            config.daemon.agent.enabled && config.daemon.agent.terminal,
            Surface::AgentTerminal,
        ),
    ] {
        gugu_server::exposure::check(addr.ip(), api_key.as_deref(), enabled, surface)
            .map_err(anyhow::Error::msg)?;
    }
    // 文件浏览白名单的条目必须是具体目录，空条目等于放开整份配置目录。
    config.daemon.web.validate()?;
    // 更新来源写错时在启动阶段就说清楚，而不是等用户点「检查更新」才报错。
    config.daemon.update.validate()?;
    // agent 配置写错（重名、缺命令、空档位）同样在启动阶段失败。
    let agent_problems = config.daemon.agent.problems();
    if !agent_problems.is_empty() {
        return Err(anyhow::anyhow!(
            "agent 配置有误:\n  - {}",
            agent_problems.join("\n  - ")
        ));
    }

    // 节点表同理：代理会拿配置里的 Key 去操作从节点，地址或 Key 配错就明确失败。
    let node_problems = config.node_problems();
    if !node_problems.is_empty() {
        return Err(anyhow::anyhow!(
            "节点配置有误:\n  - {}",
            node_problems.join("\n  - ")
        ));
    }

    let config_dir = config_path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let log_base = config
        .daemon
        .log_dir
        .as_ref()
        .map(|d| gugu_core::config::resolve_relative_path(d, &config_dir))
        .unwrap_or_else(|| config_dir.clone());
    let log_guard = init_logging(&log_base);
    if template_created {
        tracing::info!(
            "未找到配置文件，已自动生成默认模板: {}，编辑后运行 gugu reload 生效",
            config_path.display()
        );
    }

    let pid = pid_path(&config, config_path);
    write_pid_file(&pid)?;

    tracing::info!("咕咕鸽进程守护 v{} 启动中...", env!("CARGO_PKG_VERSION"));
    tracing::info!(
        "配置文件: {}",
        gugu_core::config::canonicalize_clean(config_path).display()
    );
    tracing::info!("进程 PID: {}", current_pid());
    config.warn_unknown_keys();
    config.warn_open_browse();

    if api_key.is_some() {
        tracing::info!("API Key 认证已启用");
    }
    if config.daemon.web.terminal {
        tracing::info!("WebUI 内置终端已启用，工作目录: {}", config_dir.display());
    }
    if !config.daemon.web.fs_roots.is_empty() {
        tracing::info!(
            "文件管理白名单: {} 个根目录",
            config.daemon.web.fs_roots.len()
        );
    }
    tracing::info!(
        "文件管理: {}",
        if config.daemon.web.fs_write {
            "可读写"
        } else {
            "只读（daemon.web.fs_write 未开启）"
        }
    );
    if !config.nodes.is_empty() {
        tracing::info!("多节点已启用，纳管 {} 台从节点", config.nodes.len());
    }

    // 启动 manager actor（内部会自动启动所有 auto_start 进程和监控循环）
    let shared = gugu_core::manager::start(&config, Some(config_path.to_path_buf()));

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let (api_shutdown_tx, api_shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
    let (api_restart_tx, api_restart_rx) = tokio::sync::mpsc::channel::<()>(1);

    // 审计与守护日志同处 log_dir，便于一并备份/清理
    // 打开终端默认落在配置文件所在目录，相对路径与配置里的写法一致
    // 白名单与 log_dir 同一套基准：相对路径相对配置文件所在目录解析
    let fs_roots: Vec<PathBuf> = config
        .daemon
        .web
        .fs_roots
        .iter()
        .map(|root| gugu_core::config::resolve_relative_path(root, &config_dir))
        .collect();
    // Web 服务器实例的路径与 fs_roots 同一套基准：相对路径相对配置文件所在目录。
    // 写在配置里的相对路径（如 `../nginx/nginx.exe`）不该随启动时的工作目录漂移。
    let mut webstack = config.daemon.webstack.clone();
    for instance in &mut webstack.instances {
        instance.binary = instance
            .binary
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
        instance.config = instance
            .config
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
    }
    if !webstack.instances.is_empty() {
        tracing::info!(
            "Web 服务器纳管: {} 个实例（{}）",
            webstack.instances.len(),
            if webstack.write {
                "可重载与改配置"
            } else {
                "只读（daemon.webstack.write 未开启）"
            }
        );
    }
    // 数据库实例的路径与 webstack 同一套基准：相对路径相对配置文件所在目录。
    let mut dbstack = config.daemon.dbstack.clone();
    for instance in &mut dbstack.instances {
        instance.binary = instance
            .binary
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
        instance.config = instance
            .config
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
        instance.datadir = instance
            .datadir
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
    }
    // 备份目录缺省落在配置目录下的 backups/db，运维不用猜工作目录在哪。
    dbstack.backup_dir = Some(match dbstack.backup_dir.as_ref() {
        Some(path) => gugu_core::config::resolve_relative_path(path, &config_dir),
        None => config_dir.join("backups").join("db"),
    });
    if !dbstack.instances.is_empty() {
        tracing::info!(
            "数据库纳管: {} 个实例（{}）",
            dbstack.instances.len(),
            if dbstack.write {
                "可执行写操作"
            } else {
                "只读（daemon.dbstack.write 未开启）"
            }
        );
    }
    // 证书路径与 webstack 同一套基准：相对路径相对配置文件所在目录。
    // ACME 账户凭据缺省落在配置目录下的 certs/acme，运维不用猜工作目录在哪。
    let mut certs = config.daemon.certs.clone();
    for entry in &mut certs.entries {
        entry.cert = gugu_core::config::resolve_relative_path(&entry.cert, &config_dir);
        entry.key = entry
            .key
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
    }
    let acme = &mut certs.acme;
    acme.webroot = acme
        .webroot
        .as_ref()
        .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
    for order in &mut acme.orders {
        order.cert = gugu_core::config::resolve_relative_path(&order.cert, &config_dir);
        order.key = gugu_core::config::resolve_relative_path(&order.key, &config_dir);
        order.webroot = order
            .webroot
            .as_ref()
            .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
    }
    let cert_state_dir = match acme.state_dir.as_ref() {
        Some(path) => gugu_core::config::resolve_relative_path(path, &config_dir),
        None => config_dir.join("certs").join("acme"),
    };
    acme.state_dir = Some(cert_state_dir.clone());
    if !certs.entries.is_empty() || !certs.acme.orders.is_empty() {
        tracing::info!(
            "证书纳管: 登记 {} 张、ACME 订单 {} 个（{}）",
            certs.entries.len(),
            certs.acme.orders.len(),
            if certs.acme.enabled {
                "自动续期已启用"
            } else {
                "自动续期未启用"
            }
        );
    }
    // 自更新服务与守护进程共用停止通道：安装完成后由它请求优雅停止，替身进程接管替换。
    let updates = std::sync::Arc::new(gugu_core::update::UpdateService::new(
        config.daemon.update.clone(),
        Some(config_path.to_path_buf()),
        Some(api_shutdown_tx.clone()),
    ));
    if config.daemon.update.auto != gugu_core::config::AutoUpdate::Off {
        tracing::info!(
            "自动更新已启用（{}，每 {} 小时检查一次）",
            config.daemon.update.auto.as_str(),
            config.daemon.update.check_hours
        );
    }
    // agent 的会话目录与各定义的默认工作目录按配置目录解析；外部 agent 自身的工作目录
    // 在创建会话时还要再校验一次，这里只做路径归一。
    let mut agent_settings = config.daemon.agent.clone();
    agent_settings.state_dir = Some(match agent_settings.state_dir.as_ref() {
        Some(path) => gugu_core::config::resolve_relative_path(path, &config_dir),
        None => config_dir.join("agent"),
    });
    for entry in &mut agent_settings.agents {
        if let Some(cwd) = entry.cwd.as_ref() {
            entry.cwd = Some(gugu_core::config::resolve_relative_path(cwd, &config_dir));
        }
    }
    if agent_settings.enabled {
        tracing::info!(
            "外部 agent 已启用: {} 个定义，允许档位 {}，命令执行{}",
            agent_settings.agents.len(),
            agent_settings
                .allow
                .iter()
                .map(|policy| policy.as_str())
                .collect::<Vec<_>>()
                .join("、"),
            if agent_settings.terminal {
                "开启"
            } else {
                "关闭"
            }
        );
    }
    let state = gugu_server::state::AppState::new(shared.clone())
        .with_api_key(api_key)
        .with_config(Some(config_path.to_path_buf()), &config)
        .with_cors_origins(config.daemon.web.cors_origins.clone())
        .with_audit_dir(Some(log_base.clone()))
        .with_terminal(config.daemon.web.terminal, Some(config_dir))
        .with_fs(fs_roots, config.daemon.web.fs_write)
        .with_upload_limit(config.daemon.web.max_upload_bytes())
        .with_webstack(&webstack)
        .with_certs(certs, cert_state_dir)
        .with_dbstack(&dbstack)
        .with_nodes(&config.nodes, config.local_node_name())
        .map_err(anyhow::Error::msg)?
        .with_agent(agent_settings)
        .with_shutdown(Some(api_shutdown_tx))
        .with_restart(Some(api_restart_tx))
        .with_updates(Some(updates.clone()));
    let server_handle = tokio::spawn(async move {
        if let Err(e) = gugu_server::run_server(addr, state, shutdown_rx).await {
            tracing::error!("Web 服务错误: {e}");
        }
    });
    updates.spawn_auto();

    Ok(CoreHandles {
        shared,
        shutdown_tx,
        server_handle,
        pid_path: pid,
        _log_guard: log_guard,
        api_shutdown_rx: Some(api_shutdown_rx),
        api_restart_rx: Some(api_restart_rx),
        restart: std::sync::Arc::new(RestartPlan::new(host, config_path, &log_base)),
    })
}

pub async fn graceful_shutdown(handles: CoreHandles) {
    tracing::info!("正在优雅停止所有进程...");
    let _ = handles.shutdown_tx.send(());

    // 请求 actor 关闭（会 stop_all）
    handles.shared.shutdown();

    match tokio::time::timeout(std::time::Duration::from_secs(5), handles.server_handle).await {
        Ok(_) => {}
        Err(_) => {
            tracing::warn!("Web 服务关闭超时，强制终止");
        }
    }

    remove_pid_file(&handles.pid_path);

    // 端口只有等旧进程真正退出才会释放，继任进程因此必须在清理完成后再拉起。
    if handles.restart.is_requested() {
        match handles.restart.spawn_successor() {
            Ok(pid) => {
                tracing::info!("重启中：继任进程已启动（PID {pid}）");
                return;
            }
            Err(e) => tracing::error!("重启失败，守护进程已停止：{e:#}"),
        }
    }
    tracing::info!("咕咕鸽进程守护已安全停止");
}
