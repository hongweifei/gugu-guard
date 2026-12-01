//! gugu CLI 入口：命令定义与分发。
//! 守护进程核心在 [`daemon`]，客户端子命令在 [`client`]，
//! 开机自启在 [`install`]，服务标识在 [`service`]。

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

mod check;
mod client;
mod daemon;
mod install;
mod lifecycle;
mod relaunch;
mod self_update;
mod service;
#[cfg(windows)]
mod windows_service;

#[derive(Parser)]
#[command(name = "gugu", about = "咕咕鸽进程守护 - 跨平台进程管理工具", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

    #[arg(long, global = true)]
    server: Option<String>,

    #[arg(long, global = true)]
    api_key: Option<String>,

    /// 操作哪台节点：`gugu nodes` 里的标识，缺省为本机 local
    #[arg(long, global = true)]
    node: Option<String>,

    #[arg(long, global = true, hide = true)]
    mode: Option<String>,

    /// 分离到后台运行（供开机自启项调用，不占用控制台）
    #[arg(long, global = true, hide = true)]
    detach: bool,
}

/// 解析配置文件路径：未显式指定时，优先使用程序同目录下的 gugu.toml，
/// 其次是当前目录下的 gugu.toml，两者都不存在时返回程序同目录路径
/// (运行时会在此自动生成)。显式传入的路径按原样使用。
fn resolve_config_path(explicit: Option<PathBuf>) -> PathBuf {
    explicit.unwrap_or_else(gugu_core::config::default_config_path)
}

#[derive(Subcommand)]
enum Commands {
    #[command(about = "启动守护进程")]
    Run,

    #[command(about = "注册开机自启 (task: 系统级 | service: Windows 服务 | user: 当前用户)")]
    Install {
        #[arg(short, long, default_value = "task")]
        mode: String,
        /// 只打印将要写入/执行的内容，不改动系统
        #[arg(long)]
        dry_run: bool,
    },

    #[command(about = "卸载开机自启")]
    Uninstall {
        #[arg(short, long, default_value = "task")]
        mode: String,
        /// 只打印将要执行的内容，不改动系统
        #[arg(long)]
        dry_run: bool,
    },

    #[command(about = "校验配置文件 (只读，不启动进程)")]
    Check,

    #[command(about = "守护进程自身生命周期 (后台启动 / 优雅停止)")]
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },

    #[command(about = "显示所有进程状态")]
    Status {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "列出已配置的进程")]
    List {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "列出中心节点纳管的节点与在线状态")]
    Nodes {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "启动指定进程")]
    Start { name: String },

    #[command(about = "停止指定进程")]
    Stop { name: String },

    #[command(about = "重启指定进程")]
    Restart { name: String },

    #[command(about = "添加一个新进程")]
    Add {
        name: String,
        #[command(flatten)]
        opts: Box<AddOptions>,
    },

    #[command(about = "移除一个进程")]
    Remove { name: String },

    #[command(about = "查看进程日志（可按级别/关键字/输出流过滤）")]
    Logs {
        name: String,
        /// 实时读取的条数上限
        #[arg(short, long, default_value = "50")]
        lines: usize,
        /// 最低级别：trace / debug / info / warn / error / fatal
        #[arg(long)]
        level: Option<String>,
        /// 关键字（空白分隔，全部命中才算匹配）
        #[arg(short = 'q', long)]
        query: Option<String>,
        /// 只查看某条输出流：stdout / stderr
        #[arg(long)]
        stream: Option<String>,
        /// 改为检索已落盘的历史日志文件
        #[arg(long)]
        file: bool,
        /// 历史检索时最多倒读的 MB 总量（当前文件与 .1–.6 备份共享）
        #[arg(long, default_value_t = 4)]
        budget_mb: u64,
        /// 历史检索的命中条数上限
        #[arg(short = 'n', long, default_value_t = 200)]
        limit: usize,
    },

    #[command(about = "查看进程指标时序 (CPU / 内存 / 连接数，默认最近 60 分钟)")]
    History {
        name: String,
        #[arg(short, long, default_value_t = 60)]
        minutes: u64,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看进程退出历史与可用率 (落盘记录，跨守护重启保留)")]
    Exits {
        name: String,
        #[arg(short, long, default_value_t = 60)]
        minutes: u64,
        /// 最多列出的事件条数
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看整机带宽时序 (所有网卡合计，非单进程口径)")]
    Net {
        #[arg(short, long, default_value_t = 60)]
        minutes: u64,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看操作审计（谁在何时对哪个进程做了什么，落盘记录）")]
    Audit {
        /// 最多返回的条数
        #[arg(short, long, default_value_t = 100)]
        limit: usize,
        /// 只看某个动作码：process.create / process.start / process.stop / group.restart ...
        #[arg(long)]
        action: Option<String>,
        /// 只看失败的操作
        #[arg(long)]
        failed: bool,
        /// 只看最近 N 分钟（0 表示不限）
        #[arg(long, default_value_t = 0)]
        since: u64,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "重新加载配置文件")]
    Reload,

    #[command(about = "检查并安装新版本（更新正在运行的守护进程）")]
    Update {
        /// 只检查，不安装
        #[arg(long)]
        check: bool,
        /// 指定要安装的版本，缺省用最新正式版
        #[arg(long)]
        version: Option<String>,
        /// 安装后不等待新版本上线
        #[arg(long)]
        no_wait: bool,
    },

    #[command(about = "文件管理：浏览、预览、下载、上传与增删改")]
    Fs {
        #[command(subcommand)]
        action: FsAction,
    },

    #[command(about = "Web 服务器：nginx / OpenResty / Caddy 的站点、校验、重载与配置")]
    Web {
        #[command(subcommand)]
        action: WebAction,
    },

    #[command(
        about = "数据库：MySQL / MariaDB / PostgreSQL / Redis / SQLite 的巡检、查询、备份与启停"
    )]
    Db {
        #[command(subcommand)]
        action: DbAction,
    },

    #[command(about = "agent：驱动 ACP agent（Claude Code / Gemini CLI / Codex 适配器）的会话")]
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },

    /// 内部：等旧进程退出后换入新二进制并重启（由更新流程拉起）
    #[command(name = "__apply-update", hide = true)]
    ApplyUpdate {
        #[arg(long)]
        target: PathBuf,
        #[arg(long)]
        pid: u32,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        no_restart: bool,
        #[arg(long)]
        no_backup: bool,
    },

    /// 内部：等旧守护进程退出后把它重新拉起来（由重启流程拉起）
    #[command(name = "__relaunch", hide = true)]
    Relaunch {
        #[arg(long)]
        pid: u32,
        /// 过程日志：替身进程没有控制台，重启的每一步都写在这里
        #[arg(long)]
        log: PathBuf,
        /// relaunch（直接拉起）/ service（sc start）/ systemd（systemctl restart）
        #[arg(long)]
        mode: String,
        /// relaunch 模式要重启的配置文件
        #[arg(long)]
        config: Option<PathBuf>,
        /// 继任守护进程的工作目录，缺省用配置目录
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// service / systemd 模式的服务名或单元名
        #[arg(long)]
        name: Option<String>,
    },
}

/// `gugu add` 的进程参数：字段多，单独成组，`Commands` 保持轻量。
#[derive(clap::Args)]
struct AddOptions {
    #[arg(short = 'x', long)]
    command: String,
    #[arg(short, long, value_delimiter = ',')]
    args: Vec<String>,
    #[arg(short, long)]
    dir: Option<String>,
    #[arg(long, value_delimiter = ',')]
    env: Vec<String>,
    #[arg(long)]
    no_auto_start: bool,
    #[arg(long)]
    no_auto_restart: bool,
    #[arg(long, default_value_t = 3)]
    max_restarts: u32,
    #[arg(long, default_value_t = 5)]
    restart_delay: u64,
    #[arg(long, default_value_t = 10)]
    stop_timeout: u64,
    #[arg(long)]
    stdout_log: Option<String>,
    #[arg(long)]
    stderr_log: Option<String>,
    /// 日志格式：auto / json / logfmt / text（默认 auto 逐档尝试）
    #[arg(long)]
    log_format: Option<String>,
    /// 日志文本编码：auto / utf-8 / gbk（默认 auto：UTF-8 优先、GBK 兜底）
    #[arg(long)]
    encoding: Option<String>,
    /// 资源硬限：CPU，如 50% / 0.5（核数）/ "50000 100000"；Linux 走 cgroup 配额，Windows 按整机占比节流
    #[arg(long)]
    cpu_max: Option<String>,
    /// 资源硬限：内存，如 512M / 2G；Linux 越界整组 OOM，Windows 限制 Job 提交内存
    #[arg(long)]
    memory_max: Option<String>,
    /// 资源硬限：进程/任务数，防 fork 炸弹；Windows 只统计进程
    #[arg(long)]
    pids_max: Option<String>,
    /// 进程监听的端口（逗号分隔）：用于启动前端口预检、连接数统计与就绪判断
    #[arg(short = 'p', long, value_delimiter = ',')]
    port: Vec<u16>,
    /// 关闭启动前的端口占用预检
    #[arg(long)]
    no_port_check: bool,
    /// 依赖就绪的最长等待秒数
    #[arg(long, default_value_t = 60)]
    ready_timeout: u64,
    #[arg(short, long)]
    start: bool,
}

/// `gugu fs` 的子命令：路径一律按守护进程所在机器解释。
#[derive(Subcommand)]
enum FsAction {
    #[command(about = "列出目录内容（缺省为白名单第一个根或当前目录）")]
    Ls {
        path: Option<String>,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看文本文件内容")]
    Cat {
        path: String,
        /// 最多读取的字节数（0 表示用服务端默认上限）
        #[arg(long, default_value_t = 0)]
        limit: u64,
    },

    #[command(about = "下载文件或目录到本地")]
    Get {
        path: String,
        /// 本地保存路径；文件缺省用远端文件名，目录缺省用目录名
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// 递归下载整个目录，保留子目录结构
        #[arg(short, long)]
        recursive: bool,
    },

    #[command(about = "上传本地文件或目录")]
    Put {
        /// 本地文件或目录路径
        local: PathBuf,
        /// 远端目标路径
        remote: String,
        /// 覆盖同名文件
        #[arg(long)]
        overwrite: bool,
        /// 递归上传整个目录，保留子目录结构
        #[arg(short, long)]
        recursive: bool,
    },

    #[command(about = "解压 zip、tar 或 tar.gz 归档")]
    Extract {
        path: String,
        /// 目标目录；缺省为归档旁的同名目录
        #[arg(short, long)]
        dest: Option<String>,
        /// 覆盖已存在的目标目录（整目录替换）
        #[arg(long)]
        overwrite: bool,
        /// 保留归档里的原结构，不把同名顶层目录提上来
        #[arg(long)]
        no_collapse: bool,
    },

    #[command(about = "新建目录")]
    Mkdir {
        path: String,
        /// 逐级创建，已存在不算错
        #[arg(short, long)]
        parents: bool,
    },

    #[command(about = "新建空文件")]
    Touch { path: String },

    #[command(about = "移动或重命名")]
    Mv {
        from: String,
        to: String,
        #[arg(long)]
        overwrite: bool,
        /// 源所在节点；与 --node 不同时走跨节点搬运
        #[arg(long)]
        from_node: Option<String>,
    },

    #[command(about = "复制文件或目录（目录递归）")]
    Cp {
        from: String,
        to: String,
        #[arg(long)]
        overwrite: bool,
    },

    #[command(about = "删除文件或目录")]
    Rm {
        path: String,
        /// 递归删除非空目录
        #[arg(short, long)]
        recursive: bool,
    },
}

/// `gugu web` 的子命令：实例名字与 `daemon.webstack.instances` 里的 name 一致。
#[derive(Subcommand)]
enum WebAction {
    #[command(about = "列出纳管的 nginx / OpenResty / Caddy 实例")]
    List {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看实例详情与站点明细")]
    Status {
        name: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "只看站点列表（域名、监听、根目录、上游与来源行）")]
    Sites {
        name: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "校验配置（nginx -t / caddy validate），不改动任何文件")]
    Test { name: String },

    #[command(about = "让运行中的实例重新加载配置（需 daemon.webstack.write）")]
    Reload { name: String },

    #[command(about = "打印配置文件内容，缺省为主配置")]
    Config {
        name: String,
        /// 配置文件路径；相对路径以实例主配置目录为基准
        #[arg(long)]
        path: Option<String>,
    },

    #[command(about = "写入配置文件：备份 → 校验 → 失败自动回滚（需 daemon.webstack.write）")]
    Save {
        name: String,
        /// 配置文件路径；相对路径以实例主配置目录为基准
        #[arg(long)]
        path: Option<String>,
        /// 从本地文件读取内容；缺省从标准输入读
        #[arg(short, long)]
        file: Option<PathBuf>,
    },

    #[command(about = "证书：巡检到期与配对，签发与续期 ACME 订单")]
    Cert {
        #[command(subcommand)]
        action: CertAction,
    },
}

/// `gugu web cert` 的子命令：巡检只读，签发与续期走 `daemon.certs.acme`。
#[derive(Subcommand)]
enum CertAction {
    #[command(about = "巡验证书：到期时间、域名覆盖、私钥配对、链完整性与续期计划")]
    List {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "签发或续期证书；指定订单名可单独签发，忽略续期阈值")]
    Renew {
        /// 订单名，与 daemon.certs.acme.orders 里的 name 一致
        #[arg(long)]
        name: Option<String>,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },
}

/// `gugu db` 的子命令：实例名字与 `daemon.dbstack.instances` 里的 name 一致。
#[derive(Subcommand)]
enum DbAction {
    #[command(about = "列出纳管的数据库实例与运行状态")]
    List {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看实例详情：关键参数与巡检结论")]
    Status {
        name: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "巡检配置与库文件，不连库、不改动任何文件")]
    Check {
        name: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "打印配置文件内容，口令值会被遮盖")]
    Config {
        name: String,
        /// 配置文件路径；相对路径以实例主配置目录为基准
        #[arg(long)]
        path: Option<String>,
    },

    #[command(about = "执行一条语句：只读语句直接可用，写语句需 daemon.dbstack.write")]
    Query {
        name: String,
        /// 语句原文；Redis 填一条命令（如 `INFO memory`）
        statement: String,
        /// 返回行数上限，缺省 200，最多 1000
        #[arg(long)]
        limit: Option<usize>,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "启动实例：动作落到实例登记的受管进程")]
    Start { name: String },

    #[command(about = "停止实例：动作落到实例登记的受管进程")]
    Stop { name: String },

    #[command(about = "重启实例：动作落到实例登记的受管进程")]
    Restart { name: String },

    #[command(about = "重载配置：数据库在启动时读取配置，因此等价于重启")]
    Reload { name: String },

    #[command(about = "写入配置文件：备份 → 落盘 → 读回比对（需 daemon.dbstack.write）")]
    Save {
        name: String,
        /// 配置文件路径；相对路径以实例主配置目录为基准
        #[arg(long)]
        path: Option<String>,
        /// 从本地文件读取内容；缺省从标准输入读
        #[arg(short, long)]
        file: Option<PathBuf>,
    },

    #[command(about = "导出一份备份；只读模式下也能备份")]
    Backup {
        name: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "列出实例已有的备份")]
    Backups {
        name: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "用备份覆盖当前库；需 daemon.dbstack.write")]
    Restore {
        name: String,
        /// 备份文件名，取自 `gugu db backups`
        file: String,
    },

    #[command(about = "删除一份备份；需 daemon.dbstack.write")]
    RmBackup {
        name: String,
        /// 备份文件名，取自 `gugu db backups`
        file: String,
    },
}

/// `gugu agent` 的子命令：会话由中心节点持有，`--on` 选会话作用于哪台节点。
#[derive(Subcommand)]
pub(crate) enum AgentAction {
    #[command(about = "列出会话：状态、agent、节点、档位与轮数")]
    List {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "列出可选的外部 agent 定义与允许的权限档位")]
    Agents {
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "新建会话并启动 agent 子进程")]
    New {
        /// agent 标识，取自 `gugu agent agents`
        #[arg(short, long)]
        agent: String,
        /// 权限档位：read-only / workspace / full，缺省只读
        #[arg(short, long, default_value = "read-only")]
        policy: gugu_core::config::AgentPolicy,
        /// 会话工作目录；缺省用 agent 定义里的 cwd
        #[arg(long)]
        cwd: Option<String>,
        /// 面板与列表里的标题；缺省由 agent 与目录拼成
        #[arg(short, long)]
        title: Option<String>,
        /// 会话作用于哪台节点：local 或 `gugu nodes` 里的标识
        #[arg(long)]
        on: Option<String>,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "查看会话详情与最近事件")]
    Show {
        id: String,
        /// 回放的事件条数
        #[arg(short, long, default_value_t = 50)]
        events: usize,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "向会话发一轮提示并回放输出")]
    Prompt {
        id: String,
        /// 提示正文；多段参数按空格拼接
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "请求取消当前一轮")]
    Cancel { id: String },

    #[command(about = "关闭会话的 agent 子进程，历史保留")]
    Close {
        id: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "续接已关闭的会话（需要外部 agent 支持 session/load）")]
    Resume {
        id: String,
        /// 以 JSON 输出，便于脚本消费
        #[arg(long)]
        json: bool,
    },

    #[command(about = "删除会话的本地记录")]
    Rm { id: String },
}

#[derive(Subcommand)]
enum DaemonAction {
    #[command(about = "后台启动守护进程（分离运行，日志进文件）")]
    Start,

    #[command(about = "优雅停止守护进程（POST /api/v1/shutdown）")]
    Stop,

    #[command(about = "重启守护进程（POST /api/v1/restart），等待服务恢复")]
    Restart,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config_path = resolve_config_path(cli.config.clone());

    match &cli.command {
        Commands::Run => {
            if cli.mode.as_deref() == Some("service") {
                #[cfg(windows)]
                {
                    return windows_service::start();
                }
                #[cfg(not(windows))]
                {
                    anyhow::bail!("Service 模式仅在 Windows 上可用");
                }
            }
            if cli.detach {
                // 开机自启项（Run 键）调用：由自己分离出一个无窗口的后台进程
                return lifecycle::start(&config_path).await;
            }
            run_daemon(&config_path, cli.api_key.clone()).await
        }
        Commands::Install { mode, dry_run } => {
            install::install_service(&config_path, mode, *dry_run)
        }
        Commands::Uninstall { mode, dry_run } => install::uninstall_service(mode, *dry_run),
        Commands::Check => check::run(&config_path),
        Commands::ApplyUpdate {
            target,
            pid,
            cwd,
            no_restart,
            no_backup,
        } => self_update::run(target, *pid, cwd.as_deref(), !*no_restart, !*no_backup),
        Commands::Relaunch {
            pid,
            log,
            mode,
            config,
            cwd,
            name,
        } => relaunch::run_helper(
            *pid,
            log,
            relaunch::Mode::parse(mode)?,
            config.as_deref(),
            cwd.as_deref(),
            name.as_deref(),
        ),
        Commands::Daemon { action } => match action {
            DaemonAction::Start => lifecycle::start(&config_path).await,
            DaemonAction::Stop => {
                lifecycle::stop(&config_path, cli.server.as_deref(), cli.api_key.as_deref()).await
            }
            DaemonAction::Restart => {
                lifecycle::restart(&config_path, cli.server.as_deref(), cli.api_key.as_deref())
                    .await
            }
        },
        // 客户端命令：逐个列出，新增命令时这里和 client::run_client 都会报编译错误，
        // 不会因为一条 `_` 兜底而把本地命令误送进客户端分发。
        command @ (Commands::Nodes { .. }
        | Commands::Status { .. }
        | Commands::List { .. }
        | Commands::Start { .. }
        | Commands::Stop { .. }
        | Commands::Restart { .. }
        | Commands::Add { .. }
        | Commands::Remove { .. }
        | Commands::Logs { .. }
        | Commands::History { .. }
        | Commands::Exits { .. }
        | Commands::Net { .. }
        | Commands::Audit { .. }
        | Commands::Update { .. }
        | Commands::Fs { .. }
        | Commands::Web { .. }
        | Commands::Db { .. }
        | Commands::Agent { .. }
        | Commands::Reload) => {
            let server_url = client::get_server_url(&config_path, cli.server.as_deref())?;
            let api_key = client::get_api_key(&config_path, cli.api_key.as_deref())?;
            client::run_client(
                command,
                &server_url,
                api_key.as_deref(),
                cli.node.as_deref(),
            )
            .await
        }
    }
}

async fn run_daemon(config_path: &Path, cli_api_key: Option<String>) -> Result<()> {
    // 日志初始化 (控制台 + 文件) 统一在 daemon::run_core 内完成
    let mut handles =
        daemon::run_core(config_path, cli_api_key, relaunch::Host::detect(None)).await?;
    let mut api_shutdown_rx = handles.api_shutdown_rx.take();
    let mut api_restart_rx = handles.api_restart_rx.take();
    #[cfg(unix)]
    let shared = handles.shared.clone();
    #[cfg(unix)]
    let config_path_owned = config_path.to_path_buf();

    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("无法注册 SIGTERM 处理器");
        let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
            .expect("无法注册 SIGHUP 处理器");

        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("收到 SIGINT (Ctrl+C)");
                    break;
                }
                _ = sigterm.recv() => {
                    tracing::info!("收到 SIGTERM");
                    break;
                }
                requested = wait_signal(&mut api_shutdown_rx) => {
                    if requested {
                        tracing::info!("收到 API 停止请求 (POST /api/v1/shutdown)");
                    } else {
                        tracing::error!("Web 服务已退出，停止通道随之关闭");
                    }
                    break;
                }
                _ = wait_signal(&mut api_restart_rx) => {
                    tracing::info!("收到 API 重启请求 (POST /api/v1/restart)");
                    handles.restart.request();
                    break;
                }
                _ = sighup.recv() => {
                    tracing::info!("收到 SIGHUP，重新加载配置...");
                    let reload_config = match gugu_core::config::AppConfig::load(&config_path_owned) {
                        Ok(c) => c,
                        Err(e) => {
                            tracing::error!("重载配置文件失败: {e}");
                            continue;
                        }
                    };
                    reload_config.warn_unknown_keys();
                    match shared.reload_config(&reload_config).await {
                        Ok(()) => tracing::info!("配置已重新加载"),
                        Err(e) => tracing::error!("重载配置失败: {e}"),
                    }
                }
            }
        }
    }

    #[cfg(not(unix))]
    {
        tokio::select! {
            r = tokio::signal::ctrl_c() => {
                r.expect("无法注册 Ctrl+C 处理器");
                tracing::info!("收到 Ctrl+C 信号");
            }
            requested = wait_signal(&mut api_shutdown_rx) => {
                if requested {
                    tracing::info!("收到 API 停止请求 (POST /api/v1/shutdown)");
                } else {
                    tracing::error!("Web 服务已退出，停止通道随之关闭");
                }
            }
            _ = wait_signal(&mut api_restart_rx) => {
                tracing::info!("收到 API 重启请求 (POST /api/v1/restart)");
                handles.restart.request();
            }
        }
    }

    daemon::graceful_shutdown(handles).await;
    Ok(())
}

/// 等待面板发来的信号（停止或重启）；未接线时永不返回。
///
/// 返回 `true` 表示确实收到了请求；`false` 表示发送端已经全部释放，
/// 也就是 Web 服务没能继续运行。两种情况都要退出，但原因不同，日志必须分开。
async fn wait_signal(rx: &mut Option<tokio::sync::mpsc::Receiver<()>>) -> bool {
    match rx {
        Some(rx) => rx.recv().await.is_some(),
        None => std::future::pending().await,
    }
}
