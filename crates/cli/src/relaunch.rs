//! 重启：旧进程退出后把守护进程重新拉起来。
//!
//! 面板上的「重启守护进程」只发一个信号，真正的接管在这里完成。三种启动形态
//! 分别对应三种接管方式：
//!
//! - 手动 `gugu run`：继任进程直接 `run -c <配置>`；
//! - Windows 服务：继任进程等旧 PID 退出后 `sc start <服务名>`；
//! - systemd 单元：继任进程执行 `systemctl restart <单元>`。
//!
//! 继任进程与旧进程完全脱离（独立进程组、不继承句柄），旧进程退出不会带走它。
//! 全过程写进 `log_dir/relaunch.log`：替身进程没有控制台，这是唯一的排障入口。

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

/// 旧进程退出的等待上限；超过就放弃拉起，把原因写进日志。
const EXIT_TIMEOUT: Duration = Duration::from_secs(60);
/// 服务管理器把状态切换为 STOPPED 的等待上限。
const SERVICE_STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Linux 上 systemd 单元名；与 `install` 生成的单元同名。
const SYSTEMD_UNIT_FALLBACK: &str = "guguguard";

/// 启动形态：重启之后由谁把进程拉起来。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Host {
    /// 手动运行：自己拉起继任进程。
    Direct,
    /// Windows 服务：退出后由继任进程执行 `sc start`。
    WindowsService(String),
    /// systemd 单元：由 `systemctl restart` 重新拉起。
    Systemd(String),
}

impl Host {
    /// 推断当前启动形态。
    ///
    /// Windows 服务无法从环境判断（`--mode service` 由命令行给出），
    /// 由调用方传入服务名；systemd 会设置 `INVOCATION_ID`，据此识别。
    #[must_use]
    pub fn detect(service: Option<&str>) -> Self {
        if let Some(name) = service {
            return Self::WindowsService(name.to_string());
        }
        if std::env::var_os("INVOCATION_ID").is_some() {
            return Self::Systemd(systemd_unit());
        }
        Self::Direct
    }

    /// 一行说明，启动日志与面板提示共用这个口径。
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Direct => "手动运行：重启后由继任进程执行 run -c".to_string(),
            Self::WindowsService(name) => format!("Windows 服务 {name}：重启后执行 sc start"),
            Self::Systemd(unit) => format!("systemd 单元 {unit}：重启后执行 systemctl restart"),
        }
    }
}

#[cfg(unix)]
fn systemd_unit() -> String {
    crate::service::SYSTEMD_UNIT.to_string()
}

#[cfg(not(unix))]
fn systemd_unit() -> String {
    SYSTEMD_UNIT_FALLBACK.to_string()
}

/// 拉起继任进程；返回它的进程号。
///
/// # Errors
/// 取不到当前可执行文件或进程启动失败时返回原因。
pub fn spawn_successor(host: &Host, config_path: &Path, log_dir: &Path) -> Result<u32> {
    let exe = std::env::current_exe().context("无法获取当前可执行文件路径")?;
    let log = log_dir.join("relaunch.log");
    let cwd = std::env::current_dir().unwrap_or_else(|_| config_path.to_path_buf());

    let mut args: Vec<OsString> = vec![
        "__relaunch".into(),
        "--pid".into(),
        std::process::id().to_string().into(),
        "--log".into(),
        log.into_os_string(),
    ];
    match host {
        Host::Direct => {
            args.push("--mode".into());
            args.push("relaunch".into());
            args.push("--config".into());
            args.push(config_path.as_os_str().to_os_string());
            args.push("--cwd".into());
            args.push(cwd.as_os_str().to_os_string());
        }
        Host::WindowsService(name) => {
            args.push("--mode".into());
            args.push("service".into());
            args.push("--name".into());
            args.push(name.into());
        }
        Host::Systemd(unit) => {
            args.push("--mode".into());
            args.push("systemd".into());
            args.push("--name".into());
            args.push(unit.into());
        }
    }
    spawn_detached(&exe, &args, &cwd)
}

/// 启动一个完全脱离当前进程的进程。
///
/// Windows 用 `DETACHED_PROCESS`：没有控制台，旧进程退出不会连带结束它；
/// Unix 用独立进程组，理由相同。标准输入输出一律丢弃，需要留痕的信息由调用方写文件。
///
/// # Errors
/// 进程创建失败时返回系统错误。
pub fn spawn_detached(exe: &Path, args: &[OsString], cwd: &Path) -> Result<u32> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        use windows_sys::Win32::Foundation::{CloseHandle, FALSE};
        use windows_sys::Win32::System::Threading::{
            CreateProcessW, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
            PROCESS_INFORMATION, STARTUPINFOW,
        };

        fn quote(value: &std::ffi::OsStr) -> Vec<u16> {
            let mut wide: Vec<u16> = Vec::new();
            wide.push(u16::from(b'"'));
            for unit in value.encode_wide() {
                if unit == u16::from(b'"') {
                    wide.push(u16::from(b'\\'));
                }
                wide.push(unit);
            }
            wide.push(u16::from(b'"'));
            wide
        }

        let mut command_line = quote(exe.as_os_str());
        for arg in args {
            command_line.push(u16::from(b' '));
            command_line.extend(quote(arg));
        }
        let mut command_line: Vec<u16> = command_line.into_iter().chain([0]).collect();
        let cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();

        let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
        startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        let created = unsafe {
            CreateProcessW(
                ptr::null(),
                command_line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                FALSE,
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW,
                ptr::null(),
                cwd_wide.as_ptr(),
                &startup,
                &mut process,
            )
        };
        if created == 0 {
            let error = std::io::Error::last_os_error();
            bail!("启动 {} 失败: {error}", exe.display());
        }
        let pid = process.dwProcessId;
        unsafe {
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
        }
        Ok(pid)
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut command = Command::new(exe);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // 独立进程组：旧进程退出不会带走继任进程
        command.process_group(0);
        let child = command
            .spawn()
            .with_context(|| format!("启动 {} 失败", exe.display()))?;
        Ok(child.id())
    }
}

/// 继任进程的接管方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 直接拉起 `run -c <配置>`。
    Relaunch,
    /// 等服务停止后 `sc start <服务名>`。
    Service,
    /// `systemctl restart <单元>`。
    Systemd,
}

impl Mode {
    /// 解析命令行取值。
    ///
    /// # Errors
    /// 取值不是三种模式之一时返回原因。
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "relaunch" => Ok(Self::Relaunch),
            "service" => Ok(Self::Service),
            "systemd" => Ok(Self::Systemd),
            other => bail!("未知的重启模式: {other}"),
        }
    }
}

/// `__relaunch` 子命令的实现：等旧进程退出，再按模式接管。
///
/// # Errors
/// 旧进程迟迟不退出、托管命令失败或日志打不开时返回原因。
pub fn run_helper(
    pid: u32,
    log_path: &Path,
    mode: Mode,
    config: Option<&Path>,
    cwd: Option<&Path>,
    name: Option<&str>,
) -> Result<()> {
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .with_context(|| format!("打开 {} 失败", log_path.display()))?;

    note(
        &mut log,
        &format!("=== 继任进程启动，等待旧进程 PID {pid} 退出（模式 {mode:?}）==="),
    );
    if !wait_for_exit(pid, EXIT_TIMEOUT) {
        bail!("等待旧进程 {pid} 退出超时，未执行重启");
    }
    note(&mut log, "旧进程已退出");

    match mode {
        Mode::Relaunch => {
            let config = config.context("relaunch 模式需要 --config")?;
            let cwd = cwd.map(Path::to_path_buf).unwrap_or_else(|| {
                config
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."))
            });
            let exe = std::env::current_exe().context("无法获取当前可执行文件路径")?;
            let args = [
                OsString::from("run"),
                OsString::from("-c"),
                config.as_os_str().to_os_string(),
            ];
            let new_pid = spawn_detached(&exe, &args, &cwd)?;
            note(&mut log, &format!("已拉起守护进程（PID {new_pid}）"));
        }
        Mode::Service => {
            let name = name.context("service 模式需要 --name")?;
            wait_service_stopped(&mut log, name)?;
            let output = std::process::Command::new("sc")
                .args(["start", name])
                .output()
                .with_context(|| format!("执行 sc start {name} 失败"))?;
            if !output.status.success() {
                bail!(
                    "sc start {name} 失败: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
            }
            note(&mut log, &format!("已请求服务管理器启动 {name}"));
        }
        Mode::Systemd => {
            let unit = name.context("systemd 模式需要 --name")?;
            // 用户级单元不需要额外权限；系统级单元在服务里通常已是 root。
            let attempts: [&[&str]; 2] = [&["--user", "restart", unit], &["restart", unit]];
            for args in attempts {
                let output = std::process::Command::new("systemctl")
                    .args(args)
                    .output()
                    .with_context(|| format!("执行 systemctl {} 失败", args.join(" ")))?;
                if output.status.success() {
                    note(&mut log, &format!("已执行 systemctl {}", args.join(" ")));
                    return Ok(());
                }
                note(
                    &mut log,
                    &format!(
                        "systemctl {} 失败: {}",
                        args.join(" "),
                        String::from_utf8_lossy(&output.stderr).trim()
                    ),
                );
            }
            bail!("systemctl restart {unit} 未能执行，请手工重启单元");
        }
    }
    Ok(())
}

/// 等旧进程退出；超时返回 `false`。与自更新共用同一份判断。
fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    gugu_core::update::installer::wait_for_exit(pid, timeout)
}

/// 轮询 `sc query`，直到服务停下。
///
/// 旧进程退出到服务状态变为 STOPPED 之间有一段窗口，此刻 `sc start` 会被拒。
fn wait_service_stopped(log: &mut std::fs::File, name: &str) -> Result<()> {
    let deadline = Instant::now() + SERVICE_STOP_TIMEOUT;
    while Instant::now() < deadline {
        let output = std::process::Command::new("sc")
            .args(["query", name])
            .output()
            .with_context(|| format!("执行 sc query {name} 失败"))?;
        let text = String::from_utf8_lossy(&output.stdout);
        if text.contains("STOPPED") {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    note(log, "等待服务状态变为 STOPPED 超时，仍尝试启动");
    Ok(())
}

fn note(log: &mut std::fs::File, message: &str) {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let _ = writeln!(log, "[{stamp}] {message}");
    let _ = log.flush();
}
