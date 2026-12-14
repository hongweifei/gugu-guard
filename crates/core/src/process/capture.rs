//! stdout/stderr 逐行采集：内存环形缓冲 + 广播 + 文件落盘与轮转。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, Mutex};

use super::logwatch::LogWatcher;
use super::types::{LogEntry, LogStream};
use crate::logs::{clean, parse_line, rotated_path, LogEncoding, LogFormat, MAX_BACKUPS};

const MAX_LOG_LINES: usize = 1000;

/// 一条输出流的采集目标：内存缓冲、广播通道、日志文件与告警分析器。
/// 打包成一个结构，`read_stream` 只关心"从哪条流读"和"读到的东西去哪"。
pub(crate) struct StreamTarget<'a> {
    pub(crate) log_path: Option<PathBuf>,
    pub(crate) buffer: Arc<Mutex<VecDeque<LogEntry>>>,
    pub(crate) log_tx: broadcast::Sender<LogEntry>,
    pub(crate) process: &'a str,
    pub(crate) max_log_size_mb: Option<u64>,
    pub(crate) watcher: Option<Arc<LogWatcher>>,
    pub(crate) format: LogFormat,
    /// 解码这一行要用的编码；落盘仍是原始字节。
    pub(crate) encoding: LogEncoding,
}

pub(crate) async fn read_stream<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    stream: LogStream,
    target: StreamTarget<'_>,
) {
    let StreamTarget {
        log_path,
        buffer,
        log_tx,
        process: name,
        max_log_size_mb,
        watcher,
        format,
        encoding,
    } = target;
    let mut buf_reader = BufReader::new(reader);
    let mut raw: Vec<u8> = Vec::with_capacity(1024);
    let mut file = open_log_file(log_path.as_deref()).await;
    // 按实际写入字节判断轮转，而不是每 256 行查一次文件大小：后者允许文件在
    // 两次检查之间无限增长（一条大日志就能越过上限），且每次检查都要一次 stat。
    let max_bytes = max_log_size_mb
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .unwrap_or(0);
    let mut written_bytes: u64 = match file.as_ref() {
        Some(file) => file.metadata().await.map(|meta| meta.len()).unwrap_or(0),
        None => 0,
    };

    loop {
        raw.clear();
        match buf_reader.read_until(b'\n', &mut raw).await {
            Ok(0) => break,
            Ok(_) => {
                // 按字节切行，可容忍非 UTF-8 输出：内存/广播按配置的编码解码，
                // 文件保留原始字节，不丢任何一行。
                let mut body: &[u8] = &raw;
                if body.last() == Some(&b'\n') {
                    body = &body[..body.len() - 1];
                }
                if body.last() == Some(&b'\r') {
                    body = &body[..body.len() - 1];
                }
                // 内存与广播里的这一份先洗掉 ANSI 转义与不可见控制符，
                // 落盘字节仍是原始内容，导出的文件可以对得上原样。
                let line = clean(&encoding.decode(body));
                let parsed = parse_line(&line, format);
                let parsed = (!parsed.is_empty()).then_some(parsed);
                if let Some(ref watcher) = watcher {
                    watcher.on_line(&line);
                }
                let entry = LogEntry {
                    timestamp: Utc::now(),
                    stream: stream.clone(),
                    line,
                    process_name: None,
                    parsed,
                };

                if let Some(f) = &mut file {
                    let mut bytes = raw.clone();
                    if bytes.last() != Some(&b'\n') {
                        bytes.push(b'\n');
                    }
                    match f.write_all(&bytes).await {
                        Ok(()) => written_bytes = written_bytes.saturating_add(bytes.len() as u64),
                        Err(e) => tracing::debug!("[{}] 写入日志文件失败: {}", name, e),
                    }
                }

                let mut buf = buffer.lock().await;
                if buf.len() >= MAX_LOG_LINES {
                    buf.pop_front();
                }
                buf.push_back(entry.clone());
                drop(buf);

                let _ = log_tx.send(entry);

                if max_bytes > 0 && written_bytes >= max_bytes {
                    file = rotate_log_file(log_path.as_deref()).await;
                    // 轮转失败时文件还在原路径继续增长；把计数归零，等下一个上限再试，
                    // 而不是每一行都重试一次改名。
                    written_bytes = 0;
                }
            }
            Err(e) => {
                tracing::debug!("[{}] 读取 {} 流错误: {}", name, stream_type(&stream), e);
                break;
            }
        }
    }
}

async fn open_log_file(path: Option<&std::path::Path>) -> Option<tokio::fs::File> {
    let p = path?;

    if let Some(parent) = p.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            tracing::debug!("创建日志目录失败 {}: {}", parent.display(), e);
        }
    }
    match tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .await
    {
        Ok(f) => Some(f),
        Err(e) => {
            tracing::debug!("打开日志文件失败 {}: {}", p.display(), e);
            None
        }
    }
}

async fn rotate_log_file(path: Option<&std::path::Path>) -> Option<tokio::fs::File> {
    let p = path?;

    // 最旧的一份让位后即被覆盖，因此磁盘上稳定保留 `.1`…`.6` 共 MAX_BACKUPS 份。
    for i in (1..MAX_BACKUPS).rev() {
        if let Err(e) = tokio::fs::rename(rotated_path(p, i), rotated_path(p, i + 1)).await {
            // 备份不存在是常态（进程刚启动时只有当前文件），不必告警。
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    "轮转日志 {} → {} 失败: {}",
                    rotated_path(p, i).display(),
                    rotated_path(p, i + 1).display(),
                    e
                );
            }
        }
    }
    if let Err(e) = tokio::fs::rename(p, rotated_path(p, 1)).await {
        tracing::warn!(
            "轮转日志 {} → {} 失败，继续写原文件: {}",
            p.display(),
            rotated_path(p, 1).display(),
            e
        );
    }

    tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .await
        .ok()
}

fn stream_type(stream: &LogStream) -> &'static str {
    match stream {
        LogStream::Stdout => "stdout",
        LogStream::Stderr => "stderr",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::support::tempdir;

    /// 旧的按行数（每 256 行）检查大小：不到 256 行的超大输出永远不会轮转。
    /// 这里用 100 条 100 KB 的行，确保跨过 1 MB 时立刻轮转。
    #[tokio::test]
    async fn rotates_on_bytes_not_line_count() {
        let dir = tempdir();
        let log_path = dir.path().join("web.log");
        let input_path = dir.path().join("input.txt");
        let line = format!("{}\n", "x".repeat(100 * 1024));
        tokio::fs::write(&input_path, line.repeat(100).as_bytes())
            .await
            .expect("写输入");
        let source = tokio::fs::File::open(&input_path).await.expect("打开输入");

        let (log_tx, _log_rx) = broadcast::channel(8);
        read_stream(
            source,
            LogStream::Stdout,
            StreamTarget {
                log_path: Some(log_path.clone()),
                buffer: Arc::new(Mutex::new(VecDeque::new())),
                log_tx,
                process: "web",
                max_log_size_mb: Some(1),
                watcher: None,
                format: LogFormat::default(),
                encoding: LogEncoding::default(),
            },
        )
        .await;

        let rotated = rotated_path(&log_path, 1);
        assert!(rotated.is_file(), "超过 1 MB 就该产生 .1 备份");
        let current = std::fs::metadata(&log_path).expect("元信息").len();
        assert!(
            current <= 1024 * 1024 + line.len() as u64,
            "当前文件应在轮转后回到上限附近，实际 {current} 字节"
        );
    }
}
