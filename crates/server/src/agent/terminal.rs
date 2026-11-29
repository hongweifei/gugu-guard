//! 会话里的终端：外部 agent 通过 `terminal/*` 在节点上跑命令。
//!
//! 一个终端就是一次命令执行：创建后立刻返回句柄，输出由后台任务累计，
//! 可以随时取增量、等退出、终止与释放。句柄只在内存里，守护进程重启后作废，
//! 与 ACP 中终端属于一次会话的语义一致。
//!
//! 输出按 UTF-8 严格解码，失败再按 GBK 兜底，与日志面板同一套口径：
//! 中文 Windows 上 `cmd` 写的是代码页 936 的字节。

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gugu_core::logs::LogEncoding;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch};

/// 一条命令的启动参数。
#[derive(Debug, Clone)]
pub struct TerminalSpec {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

/// 取一次输出的结果。
#[derive(Debug, Clone)]
pub struct Output {
    pub text: String,
    /// 输出超过缓冲上限，返回的只是尾部。
    pub truncated: bool,
    pub exit_code: Option<i32>,
}

/// 一个终端的运行期状态。
struct Slot {
    /// 已累计的输出；上限由创建时的配置决定，超出后保留尾部。
    buffer: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
    /// 退出码；`None` 表示仍在运行。
    exit: watch::Receiver<Option<i32>>,
    kill: mpsc::Sender<()>,
}

/// 会话内终端的句柄表。
pub struct TerminalTable {
    slots: Mutex<HashMap<String, Slot>>,
    seq: AtomicU64,
    /// 单个终端保留的字节上限。
    limit: usize,
}

impl TerminalTable {
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(1),
            limit: limit.max(1024),
        }
    }

    /// 启动一条命令，返回句柄标识。
    ///
    /// # Errors
    /// 命令无法启动、工作目录不存在或句柄表被占用时返回原因。
    pub fn create(&self, spec: &TerminalSpec) -> Result<String, String> {
        if !spec.cwd.is_dir() {
            return Err(format!("工作目录不存在: {}", spec.cwd.display()));
        }
        let mut command = tokio::process::Command::new(&spec.command);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, value) in &spec.env {
            command.env(name, value);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("无法启动 {}: {error}", spec.command))?;

        let buffer = Arc::new(Mutex::new(Vec::new()));
        let truncated = Arc::new(AtomicBool::new(false));
        if let Some(stdout) = child.stdout.take() {
            spawn_collector(
                stdout,
                Arc::clone(&buffer),
                Arc::clone(&truncated),
                self.limit,
            );
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_collector(
                stderr,
                Arc::clone(&buffer),
                Arc::clone(&truncated),
                self.limit,
            );
        }

        let (exit_tx, exit_rx) = watch::channel(None);
        let (kill_tx, mut kill_rx) = mpsc::channel::<()>(1);
        tokio::spawn(async move {
            let code = tokio::select! {
                status = child.wait() => status.ok().and_then(|status| status.code()),
                _ = kill_rx.recv() => {
                    let _ = child.start_kill();
                    child
                        .wait()
                        .await
                        .ok()
                        .and_then(|status| status.code())
                }
            };
            let _ = exit_tx.send(Some(code.unwrap_or(-1)));
        });

        let id = format!("term-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let mut slots = self.slots.lock().map_err(|_| "终端表损坏".to_string())?;
        slots.insert(
            id.clone(),
            Slot {
                buffer,
                truncated,
                exit: exit_rx,
                kill: kill_tx,
            },
        );
        Ok(id)
    }

    /// 取当前输出；`limit` 为字节上限，0 表示用表的上限。
    ///
    /// # Errors
    /// 句柄不存在时返回原因。
    pub fn output(&self, id: &str, limit: usize) -> Result<Output, String> {
        let slot = {
            let slots = self.slots.lock().map_err(|_| "终端表损坏".to_string())?;
            slots.get(id).map(|slot| {
                let exit = *slot.exit.borrow();
                (Arc::clone(&slot.buffer), Arc::clone(&slot.truncated), exit)
            })
        };
        let Some((buffer, truncated, exit)) = slot else {
            return Err(format!("终端 {id} 不存在或已释放"));
        };
        let limit = if limit == 0 { self.limit } else { limit };
        let bytes = buffer.lock().map_err(|_| "终端输出损坏".to_string())?;
        let (text, clipped) = clip(&bytes, limit);
        Ok(Output {
            text,
            truncated: clipped || truncated.load(Ordering::Relaxed),
            exit_code: exit,
        })
    }

    /// 等命令退出；已经退出的立即返回。
    ///
    /// # Errors
    /// 句柄不存在时返回原因。
    pub async fn wait(&self, id: &str) -> Result<Option<i32>, String> {
        let mut exit = {
            let slots = self.slots.lock().map_err(|_| "终端表损坏".to_string())?;
            slots
                .get(id)
                .map(|slot| slot.exit.clone())
                .ok_or_else(|| format!("终端 {id} 不存在或已释放"))?
        };
        if let Some(code) = *exit.borrow() {
            return Ok(Some(code));
        }
        exit.changed()
            .await
            .map_err(|_| format!("终端 {id} 的退出状态不可用"))?;
        let code = *exit.borrow();
        Ok(code)
    }

    /// 终止命令；已经退出的视为成功。
    ///
    /// # Errors
    /// 句柄不存在时返回原因。
    pub fn kill(&self, id: &str) -> Result<(), String> {
        let slots = self.slots.lock().map_err(|_| "终端表损坏".to_string())?;
        let slot = slots
            .get(id)
            .ok_or_else(|| format!("终端 {id} 不存在或已释放"))?;
        let _ = slot.kill.try_send(());
        Ok(())
    }

    /// 释放句柄：先终止进程，再把它从表里移除。
    ///
    /// # Errors
    /// 句柄不存在时返回原因。
    pub fn release(&self, id: &str) -> Result<(), String> {
        let slot = {
            let mut slots = self.slots.lock().map_err(|_| "终端表损坏".to_string())?;
            slots
                .remove(id)
                .ok_or_else(|| format!("终端 {id} 不存在或已释放"))?
        };
        let _ = slot.kill.try_send(());
        Ok(())
    }

    /// 关闭全部终端，用于会话结束时收尾。
    pub fn close_all(&self) {
        if let Ok(mut slots) = self.slots.lock() {
            for (_, slot) in slots.drain() {
                let _ = slot.kill.try_send(());
            }
        }
    }
}

impl Drop for TerminalTable {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// 读任务：把子进程输出追加进缓冲区，超出上限时丢弃最前面的字节。
fn spawn_collector(
    mut source: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    buffer: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
    limit: usize,
) {
    tokio::spawn(async move {
        let mut chunk = [0u8; 8192];
        loop {
            match source.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    let Ok(mut buffer) = buffer.lock() else {
                        break;
                    };
                    buffer.extend_from_slice(&chunk[..read]);
                    if buffer.len() > limit {
                        let cut = buffer.len() - limit;
                        buffer.drain(..cut);
                        // 从行首起算：丢弃半行，也避免从多字节字符中间开始解码。
                        if let Some(pos) = buffer.iter().position(|byte| *byte == b'\n') {
                            buffer.drain(..=pos);
                        }
                        truncated.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
    });
}

/// 解码整段输出并按字节上限保留尾部，截点落在字符边界上。
fn clip(bytes: &[u8], limit: usize) -> (String, bool) {
    let text = LogEncoding::Auto.decode(bytes);
    if text.len() <= limit {
        return (text, false);
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn shell(script: &str) -> TerminalSpec {
        #[cfg(windows)]
        let spec = TerminalSpec {
            command: "cmd".to_string(),
            args: vec!["/C".to_string(), script.to_string()],
            env: Vec::new(),
            cwd: std::env::temp_dir(),
        };
        #[cfg(unix)]
        let spec = TerminalSpec {
            command: "sh".to_string(),
            args: vec!["-c".to_string(), script.to_string()],
            env: Vec::new(),
            cwd: std::env::temp_dir(),
        };
        spec
    }

    #[tokio::test]
    async fn captures_output_and_exit_code() {
        let table = TerminalTable::new(4096);
        #[cfg(windows)]
        let id = table.create(&shell("echo hello")).expect("启动");
        #[cfg(unix)]
        let id = table.create(&shell("echo hello")).expect("启动");
        let code = table.wait(&id).await.expect("等待退出");
        assert_eq!(code, Some(0));
        let output = table.output(&id, 0).expect("取输出");
        assert!(output.text.contains("hello"), "{}", output.text);
        assert_eq!(output.exit_code, Some(0));
        table.release(&id).expect("释放");
        assert!(table.output(&id, 0).is_err(), "释放后不应再能取输出");
    }

    #[tokio::test]
    async fn keeps_the_tail_when_output_exceeds_the_limit() {
        let table = TerminalTable::new(1024);
        #[cfg(windows)]
        let script = "for /L %i in (1,1,200) do @echo 0123456789";
        #[cfg(unix)]
        let script = "for i in $(seq 1 200); do echo 0123456789; done";
        let id = table.create(&shell(script)).expect("启动");
        table.wait(&id).await.expect("等待退出");
        let output = table.output(&id, 0).expect("取输出");
        assert!(output.truncated, "超过上限应标记截断");
        assert!(
            output.text.len() <= 1024,
            "输出超过上限: {}",
            output.text.len()
        );
        assert!(output.text.contains("0123456789"), "尾部应有内容");
        table.release(&id).expect("释放");
    }

    #[tokio::test]
    async fn waiting_tolerates_a_missing_handle() {
        let table = TerminalTable::new(4096);
        let error = table.wait("term-404").await.expect_err("不存在应报错");
        assert!(error.contains("term-404"), "{error}");
    }

    /// 中文 Windows 的 cmd 写 GBK，取输出时要还原成可读文本。
    #[test]
    fn decodes_output_from_the_local_code_page() {
        // “你好”的 GBK 字节，代码页 936 下的输出形态。
        let gbk = [0xC4, 0xE3, 0xBA, 0xC3];
        let (text, truncated) = clip(&gbk, 4096);
        assert_eq!(text, "你好");
        assert!(!truncated);
    }

    #[test]
    fn clipping_keeps_the_tail_on_a_character_boundary() {
        let text = "ab你cd";
        let (clipped, truncated) = clip(text.as_bytes(), 4);
        assert!(truncated, "超出上限应标记截断");
        assert_eq!(clipped, "cd", "截点要落在字符边界上");
        let (whole, truncated) = clip(text.as_bytes(), 4096);
        assert_eq!(whole, text);
        assert!(!truncated);
    }

    #[tokio::test]
    async fn a_missing_working_directory_is_rejected() {
        let table = TerminalTable::new(4096);
        let mut spec = shell("echo hi");
        spec.cwd = PathBuf::from("D:/gugu-definitely-missing-directory");
        assert!(table
            .create(&spec)
            .expect_err("目录不存在应拒绝")
            .contains("工作目录"));
    }

    #[tokio::test]
    async fn kill_terminates_a_long_running_command() {
        let table = TerminalTable::new(4096);
        #[cfg(windows)]
        let id = table
            .create(&shell("ping -n 30 127.0.0.1 > NUL"))
            .expect("启动");
        #[cfg(unix)]
        let id = table.create(&shell("sleep 30")).expect("启动");
        tokio::time::sleep(Duration::from_millis(200)).await;
        table.kill(&id).expect("终止");
        let code = tokio::time::timeout(Duration::from_secs(5), table.wait(&id))
            .await
            .expect("应在超时前退出")
            .expect("取退出码");
        assert_ne!(code, Some(0), "被终止的命令退出码不应为 0");
        table.release(&id).expect("释放");
    }
}
