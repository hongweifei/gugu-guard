//! SQLite 库文件巡检：文件头、页布局与完整性检查。
//!
//! SQLite 没有服务端进程与监听端口，状态完全来自文件：文件头 100 字节记录了页大小、
//! 页数、文本编码与写入格式（回滚日志 / WAL）。完整性检查调用 `sqlite3` 客户端的
//! `PRAGMA integrity_check`，客户端不在时跳过并说明。

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use crate::process::format_bytes;

use super::{Finding, Instance, Level, Setting};

/// 完整性检查的时限：大库在慢盘上要几秒，给足余量但不无限等。
const INTEGRITY_TIMEOUT: Duration = Duration::from_secs(20);

/// SQLite 文件头的固定长度。
const HEADER_LEN: usize = 100;

pub(super) fn inspect(instance: &Instance) -> Result<(Vec<Setting>, Vec<Finding>), String> {
    let path = database_path(instance)?;
    let meta = std::fs::metadata(&path)
        .map_err(|error| format!("读取 {} 失败: {error}", path.display()))?;
    let mut file = std::fs::File::open(&path)
        .map_err(|error| format!("打开 {} 失败: {error}", path.display()))?;
    let mut header = [0_u8; HEADER_LEN];
    let read = file
        .read(&mut header)
        .map_err(|error| format!("读取 {} 失败: {error}", path.display()))?;
    // 先用 16 字节魔数判定格式，再要求完整 100 字节头：短文件也能得到准确的结论。
    if read < 16 || &header[0..16] != b"SQLite format 3\0" {
        return Err(format!(
            "{} 不是 SQLite 3 数据库（文件头不匹配）",
            path.display()
        ));
    }
    if read < HEADER_LEN {
        return Err(format!(
            "{} 只有 {read} 字节，SQLite 文件头需要 {HEADER_LEN} 字节",
            path.display()
        ));
    }

    let raw_page_size = u16::from_be_bytes([header[16], header[17]]);
    let page_size = if raw_page_size == 1 {
        65_536_u64
    } else {
        u64::from(raw_page_size)
    };
    let write_version = header[18];
    let read_version = header[19];
    let reserved = header[20];
    let page_count = u64::from(be_u32(&header[28..32]));
    let freelist = u64::from(be_u32(&header[36..40]));
    let schema_format = be_u32(&header[44..48]);
    let encoding = be_u32(&header[56..60]);
    let user_version = be_u32(&header[60..64]);
    let application_id = be_u32(&header[68..72]);
    let library_version = be_u32(&header[96..100]);

    let settings = vec![
        Setting {
            key: "page_size".to_string(),
            value: format_bytes(page_size),
            line: 0,
            section: None,
        },
        Setting {
            key: "page_count".to_string(),
            value: page_count.to_string(),
            line: 0,
            section: None,
        },
        Setting {
            key: "file_size".to_string(),
            value: format_bytes(meta.len()),
            line: 0,
            section: None,
        },
        Setting {
            key: "encoding".to_string(),
            value: encoding_name(encoding).to_string(),
            line: 0,
            section: None,
        },
        Setting {
            key: "journal_mode".to_string(),
            value: journal_name(write_version).to_string(),
            line: 0,
            section: None,
        },
        Setting {
            key: "schema_format".to_string(),
            value: schema_format.to_string(),
            line: 0,
            section: None,
        },
        Setting {
            key: "library_version".to_string(),
            value: version_text(library_version),
            line: 0,
            section: None,
        },
    ];

    let mut findings = Vec::new();
    if !(512..=65_536).contains(&page_size) || !page_size.is_power_of_two() {
        findings.push(Finding::new(
            Level::Error,
            "bad-page-size",
            format!("页大小 {page_size} 不是 512..65536 之间的 2 的幂，文件头已损坏"),
        ));
    }
    if page_count == 0 {
        findings.push(Finding::new(
            Level::Error,
            "empty-database",
            "页数为 0：数据库尚未写入任何内容，或文件头未及时落盘",
        ));
    }
    let expected = page_size.saturating_mul(page_count);
    if page_count > 0 && meta.len() < expected {
        findings.push(Finding::new(
            Level::Error,
            "truncated-file",
            format!(
                "文件 {} 小于页数声明 {}，数据库被截断",
                format_bytes(meta.len()),
                format_bytes(expected)
            ),
        ));
    } else if page_count > 0 && meta.len() > expected {
        findings.push(Finding::new(
            Level::Info,
            "trailing-bytes",
            format!(
                "文件比页布局多出 {}：常见于未合并的 WAL 或尾部残留",
                format_bytes(meta.len() - expected)
            ),
        ));
    }
    if page_count > 0 && freelist * 2 > page_count {
        findings.push(Finding::new(
            Level::Info,
            "freelist-large",
            format!("空闲页 {freelist}/{page_count}，超过一半，可考虑 VACUUM"),
        ));
    }
    if read_version != write_version {
        findings.push(Finding::new(
            Level::Warn,
            "version-mismatch",
            format!("读格式 {read_version} 与写格式 {write_version} 不一致"),
        ));
    }
    if encoding_name(encoding) == "未知" {
        findings.push(Finding::new(
            Level::Warn,
            "unknown-encoding",
            format!("文本编码字段 {encoding} 不是 1/2/3"),
        ));
    }
    if reserved != 0 {
        findings.push(Finding::new(
            Level::Info,
            "reserved-bytes",
            format!("每页保留 {reserved} 字节，常见于加密扩展"),
        ));
    }
    if user_version != 0 {
        findings.push(Finding::new(
            Level::Info,
            "user-version",
            format!("user_version = {user_version}"),
        ));
    }
    if application_id != 0 {
        findings.push(Finding::new(
            Level::Info,
            "application-id",
            format!("application_id = {application_id:#010x}"),
        ));
    }
    if meta.permissions().readonly() {
        findings.push(Finding::new(
            Level::Info,
            "read-only-file",
            "库文件只读：写入会失败，确认这是有意的",
        ));
    }
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    if wal.is_file() {
        findings.push(Finding::new(
            Level::Info,
            "wal-present",
            format!("存在 {}，未合并的写入还在 WAL 里", wal.display()),
        ));
    }
    Ok((settings, findings))
}

/// 完整性检查：客户端可用时执行，输出原样带回。
pub(super) fn integrity(instance: &Instance) -> Option<Finding> {
    let path = database_path(instance).ok()?;
    let program = crate::exec::find_in_path(instance.engine.client_program())?;
    let exec = crate::exec::exec(
        &program,
        [path.to_string_lossy().as_ref(), "PRAGMA integrity_check;"],
        INTEGRITY_TIMEOUT,
    )
    .ok()?;
    let text = exec.text.trim();
    if exec.succeeded() && text.eq_ignore_ascii_case("ok") {
        return Some(Finding::new(
            Level::Info,
            "integrity-ok",
            "PRAGMA integrity_check 通过",
        ));
    }
    Some(Finding::new(
        Level::Error,
        "integrity-failed",
        format!("PRAGMA integrity_check 报告问题：{text}"),
    ))
}

/// 库文件路径：相对路径以配置文件所在目录为基准，没有配置文件时必须写绝对路径。
pub(super) fn database_path(instance: &Instance) -> Result<PathBuf, String> {
    let value = instance
        .database
        .as_deref()
        .ok_or_else(|| "缺少 database（SQLite 的数据库文件路径）".to_string())?;
    let path = PathBuf::from(value);
    if path.is_absolute() {
        return Ok(path);
    }
    match instance.config.as_deref() {
        Some(config) => Ok(super::resolve_relative(config, value)),
        None => Err(format!(
            "SQLite 的 database「{value}」是相对路径，请写成绝对路径"
        )),
    }
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn encoding_name(encoding: u32) -> &'static str {
    match encoding {
        1 => "UTF-8",
        2 => "UTF-16le",
        3 => "UTF-16be",
        _ => "未知",
    }
}

fn journal_name(version: u8) -> &'static str {
    match version {
        2 => "WAL",
        1 => "回滚日志",
        _ => "未知",
    }
}

/// 文件头里的库版本是 `major * 1000000 + minor * 1000 + patch`。
fn version_text(value: u32) -> String {
    if value == 0 {
        return "未记录".to_string();
    }
    format!(
        "{}.{}.{}",
        value / 1_000_000,
        value / 1000 % 1000,
        value % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// 造一个最小可用的 SQLite 文件头：100 字节头加若干空页。
    fn write_fake(path: &Path, page_size: u16, pages: u32, encoding: u32) {
        let mut header = [0_u8; 100];
        header[0..16].copy_from_slice(b"SQLite format 3\0");
        header[16..18].copy_from_slice(&page_size.to_be_bytes());
        header[18] = 1;
        header[19] = 1;
        header[21] = 64;
        header[22] = 32;
        header[23] = 32;
        header[28..32].copy_from_slice(&pages.to_be_bytes());
        header[44..48].copy_from_slice(&4_u32.to_be_bytes());
        header[56..60].copy_from_slice(&encoding.to_be_bytes());
        header[96..100].copy_from_slice(&3_045_001_u32.to_be_bytes());
        let mut bytes = header.to_vec();
        bytes.resize(page_size as usize * pages as usize, 0);
        std::fs::write(path, bytes).expect("写假库");
    }

    fn instance_for(path: PathBuf) -> Instance {
        let mut instance = Instance::for_test(crate::dbstack::Engine::Sqlite, PathBuf::new());
        instance.config = None;
        instance.database = Some(path.to_string_lossy().to_string());
        instance
    }

    #[test]
    fn a_valid_header_yields_the_page_layout() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("app.db");
        write_fake(&path, 4096, 3, 1);
        let (settings, findings) = inspect(&instance_for(path)).expect("应能解析");
        assert!(settings
            .iter()
            .any(|s| s.key == "page_size" && s.value == "4.0 KB"));
        assert!(settings
            .iter()
            .any(|s| s.key == "page_count" && s.value == "3"));
        assert!(
            findings.iter().all(|f| f.level != Level::Error),
            "{findings:?}"
        );
    }

    #[test]
    fn a_truncated_file_is_an_error() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("cut.db");
        write_fake(&path, 4096, 2, 1);
        // 截掉一页
        let bytes = std::fs::read(&path).expect("读回");
        std::fs::write(&path, &bytes[..bytes.len() - 100]).expect("截断");
        let (_, findings) = inspect(&instance_for(path)).expect("应能解析");
        assert!(findings.iter().any(|f| f.code == "truncated-file"));
    }

    #[test]
    fn a_foreign_file_is_rejected_with_a_clear_reason() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("plain.txt");
        std::fs::write(
            &path,
            "this is not a database at all, and it is long enough to be read",
        )
        .expect("写文件");
        let error = inspect(&instance_for(path)).expect_err("应被拒绝");
        assert!(error.contains("不是 SQLite 3 数据库"), "{error}");
    }

    #[test]
    fn a_relative_path_needs_a_config_directory() {
        let mut instance = Instance::for_test(crate::dbstack::Engine::Sqlite, PathBuf::new());
        instance.config = None;
        instance.database = Some("app.db".to_string());
        let error = database_path(&instance).expect_err("相对路径应被拒绝");
        assert!(error.contains("绝对路径"), "{error}");
    }

    #[test]
    fn the_library_version_is_split_into_three_parts() {
        assert_eq!(version_text(3_045_001), "3.45.1");
        assert_eq!(version_text(0), "未记录");
    }
}
