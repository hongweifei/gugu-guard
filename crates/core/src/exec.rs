//! 直接执行外部命令：不经 shell，带超时、输出截断与可选环境变量。
//!
//! 命令输出走管道时，子进程容易堵在写满的 64 KiB 缓冲里（nginx 校验、数据库导出都会），
//! 所以这里把标准输出与标准错误一起重定向到临时文件，等进程退出后再读回一段。
//!
//! 环境变量用于传递凭据：数据库客户端从 `MYSQL_PWD` / `PGPASSWORD` 读密码，
//! 口令因此只存在于本次调用的进程环境里，不落配置、不进命令行参数。

use std::ffi::OsStr;
use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 读回的输出上限：校验失败时的报错通常几十行，再多也没有诊断价值。
const MAX_OUTPUT: usize = 8 * 1024;
/// 轮询子进程状态的间隔。
const POLL: Duration = Duration::from_millis(20);
/// 一次执行的结果。
#[derive(Debug, Clone)]
pub struct Exec {
    /// 退出码；被信号终止时为 None。
    pub code: Option<i32>,
    /// 合并后的标准输出与标准错误，已截断到 [`MAX_OUTPUT`]。
    pub text: String,
    pub elapsed_ms: u64,
}

impl Exec {
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.code == Some(0)
    }
}

/// 在 PATH 里找可执行文件；Windows 补 `.exe` 后缀。
#[must_use]
pub fn find_in_path(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let direct = dir.join(program);
        if direct.is_file() {
            return Some(direct);
        }
        if cfg!(windows) {
            let exe = dir.join(format!("{program}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// 执行命令并等待结束。
///
/// # Errors
/// 可执行文件无法启动，或超过 `timeout` 仍未结束时返回原因。
pub fn exec<I, S>(binary: &Path, args: I, timeout: Duration) -> Result<Exec, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(binary, args, timeout, None, &[], MAX_OUTPUT)
}

/// 在指定目录里执行。nginx 的相对路径（`temp/`、`logs/`）按 prefix 解析，
/// Windows 便携版的 prefix 就是二进制所在目录，工作目录不设成它会找不到这些目录。
///
/// # Errors
/// 同 [`exec`]。
pub fn exec_in<I, S>(binary: &Path, args: I, timeout: Duration, cwd: &Path) -> Result<Exec, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(binary, args, timeout, Some(cwd), &[], MAX_OUTPUT)
}

/// 带工作目录与环境变量执行：数据库客户端用这个形态传口令。
///
/// # Errors
/// 同 [`exec`]。
pub fn exec_with<I, S>(
    binary: &Path,
    args: I,
    timeout: Duration,
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
) -> Result<Exec, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(binary, args, timeout, cwd, envs, MAX_OUTPUT)
}

/// 带输出上限执行：查询控制台要拿回完整结果集，8 KiB 的默认上限会截掉数据。
///
/// # Errors
/// 同 [`exec_with`]。
pub fn exec_limited<I, S>(
    binary: &Path,
    args: I,
    timeout: Duration,
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    max_output: usize,
) -> Result<Exec, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(binary, args, timeout, cwd, envs, max_output)
}

fn run<I, S>(
    binary: &Path,
    args: I,
    timeout: Duration,
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    max_output: usize,
) -> Result<Exec, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let started = Instant::now();
    let log = temp_path();
    let file =
        File::create(&log).map_err(|e| format!("无法创建临时输出文件 {}: {e}", log.display()))?;
    let sink = file
        .try_clone()
        .map_err(|e| format!("无法复制临时文件句柄: {e}"))?;

    let mut command = Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(sink));
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    let spawned = command.spawn();

    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let _ = std::fs::remove_file(&log);
            return Err(format!("无法执行 {}: {e}", binary.display()));
        }
    };

    let deadline = started + timeout;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let text = read_text(&log, max_output);
                    let _ = std::fs::remove_file(&log);
                    return Err(format!(
                        "{} 在 {} 秒内没有结束，已终止{}",
                        binary.display(),
                        timeout.as_secs(),
                        if text.is_empty() {
                            String::new()
                        } else {
                            format!("；已产生的输出：{text}")
                        }
                    ));
                }
                std::thread::sleep(POLL);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&log);
                return Err(format!("等待 {} 结束时出错: {e}", binary.display()));
            }
        }
    };

    let text = read_text(&log, max_output);
    let _ = std::fs::remove_file(&log);
    Ok(Exec {
        code,
        text,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

/// 临时文件名以 `.gugu-` 开头，与其他模块的中间产物一致。
fn temp_path() -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(".gugu-exec-{}-{nanos}.log", std::process::id()))
}

/// 读回输出：UTF-8 损坏时按有损转换处理，超长截断并注明。
fn read_text(path: &Path, max_output: usize) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    let clipped = bytes.len() > max_output;
    let slice = if clipped {
        &bytes[..max_output]
    } else {
        &bytes[..]
    };
    let mut text = String::from_utf8_lossy(slice).trim().to_string();
    if clipped {
        text.push_str("\n…（输出过长，已截断）");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn echo() -> (&'static Path, Vec<&'static str>) {
        (Path::new("cmd"), vec!["/C", "echo hello"])
    }

    #[cfg(unix)]
    fn echo() -> (&'static Path, Vec<&'static str>) {
        (Path::new("echo"), vec!["hello"])
    }

    #[test]
    fn captures_output_and_exit_code() {
        let (binary, args) = echo();
        let exec = exec(binary, args, Duration::from_secs(5)).expect("命令应能执行");
        assert!(exec.succeeded(), "退出码 {:?}", exec.code);
        assert!(exec.text.contains("hello"), "{}", exec.text);
    }

    #[test]
    fn a_missing_binary_is_an_error_rather_than_a_panic() {
        let error = exec(
            Path::new("gugu-definitely-missing"),
            Vec::<&str>::new(),
            Duration::from_secs(1),
        )
        .expect_err("不存在的命令应报错");
        assert!(error.contains("无法执行"), "{error}");
    }

    #[test]
    fn the_working_directory_is_honoured() {
        let dir = std::env::temp_dir().join(format!("gugu-exec-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        // Windows 用 `cd` 打印当前目录，Unix 用 `pwd`。
        #[cfg(windows)]
        let (binary, args) = ("cmd", vec!["/C", "cd"]);
        #[cfg(unix)]
        let (binary, args) = ("pwd", Vec::<&str>::new());
        let exec =
            exec_in(Path::new(binary), args, Duration::from_secs(5), &dir).expect("命令应能执行");
        let canonical = std::fs::canonicalize(&dir).expect("取真实路径");
        let printed = std::fs::canonicalize(exec.text.trim()).unwrap_or_default();
        assert_eq!(printed, canonical, "{}", exec.text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn environment_variables_reach_the_child() {
        let exec = exec_with(
            Path::new("cmd"),
            ["/C", "echo %GUGU_EXEC_PROBE%"],
            Duration::from_secs(5),
            None,
            &[("GUGU_EXEC_PROBE", "carried")],
        )
        .expect("命令应能执行");
        assert_eq!(exec.text.trim(), "carried");
    }

    #[cfg(unix)]
    #[test]
    fn environment_variables_reach_the_child() {
        let exec = exec_with(
            Path::new("sh"),
            ["-c", "printf %s \"$GUGU_EXEC_PROBE\""],
            Duration::from_secs(5),
            None,
            &[("GUGU_EXEC_PROBE", "carried")],
        )
        .expect("命令应能执行");
        assert_eq!(exec.text.trim(), "carried");
    }

    #[test]
    fn long_output_is_truncated_with_a_marker() {
        let text = "x".repeat(MAX_OUTPUT * 2);
        let path = temp_path();
        std::fs::write(&path, &text).expect("写临时文件");
        let read = read_text(&path, MAX_OUTPUT);
        let _ = std::fs::remove_file(&path);
        assert!(
            read.ends_with("（输出过长，已截断）"),
            "{}",
            &read[read.len() - 40..]
        );
        assert!(read.len() < MAX_OUTPUT + 64);
    }
}
