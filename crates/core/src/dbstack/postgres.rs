//! PostgreSQL 的 `postgresql.conf` 巡检：监听面、容量参数与口令加密方式。

use super::parse;
use super::{Finding, Instance, Level, Setting};

const COMMENT: &[char] = &['#'];

/// 详情页展示的关键参数。
const KEYS: &[&str] = &[
    "port",
    "listen_addresses",
    "unix_socket_directories",
    "data_directory",
    "max_connections",
    "shared_buffers",
    "work_mem",
    "maintenance_work_mem",
    "ssl",
    "password_encryption",
    "log_directory",
    "logging_collector",
];

/// 按容量解释的参数：值带 `kB/MB/GB` 单位，也有纯字节的写法。
const SIZES: &[&str] = &[
    "shared_buffers",
    "work_mem",
    "maintenance_work_mem",
    "effective_cache_size",
    "wal_buffers",
];

pub(super) fn inspect(instance: &Instance) -> Result<(Vec<Setting>, Vec<Finding>), String> {
    let path = instance
        .config
        .as_deref()
        .ok_or_else(|| "缺少配置路径".to_string())?;
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读取 {} 失败: {error}", path.display()))?;
    let pairs = parse::parse_pairs(&text, COMMENT);

    let mut settings = Vec::new();
    for key in KEYS {
        if let Some(entry) = find_key(&pairs, key) {
            settings.push(Setting::from_entry(entry, None));
        }
    }

    let mut findings = Vec::new();
    if let Some(entry) = find_key(&pairs, "port") {
        match entry.value.trim().parse::<u16>() {
            Ok(0) => findings
                .push(Finding::new(Level::Error, "bad-port", "port 不能为 0").at(entry.line)),
            Ok(_) => {}
            Err(_) => findings.push(
                Finding::new(
                    Level::Error,
                    "bad-port",
                    format!("port「{}」不是有效端口", entry.value),
                )
                .at(entry.line),
            ),
        }
    }
    if let Some(entry) = find_key(&pairs, "listen_addresses") {
        if is_public_bind(&entry.value) {
            findings.push(
                Finding::new(
                    Level::Warn,
                    "public-bind",
                    "listen_addresses 对所有地址开放，确认前面有防火墙与 pg_hba.conf 限制",
                )
                .at(entry.line),
            );
        }
    }
    for key in SIZES {
        if let Some(entry) = find_key(&pairs, key) {
            if parse::parse_size(&entry.value).is_none() {
                findings.push(
                    Finding::new(
                        Level::Warn,
                        "bad-size",
                        format!("{key}「{}」不是可识别的容量", entry.value),
                    )
                    .at(entry.line),
                );
            }
        }
    }
    if let Some(entry) = find_key(&pairs, "max_connections") {
        match entry.value.trim().parse::<u32>() {
            Ok(0) => findings.push(
                Finding::new(
                    Level::Error,
                    "bad-max-connections",
                    "max_connections 不能为 0",
                )
                .at(entry.line),
            ),
            Ok(_) => {}
            Err(_) => findings.push(
                Finding::new(
                    Level::Error,
                    "bad-max-connections",
                    format!("max_connections「{}」不是整数", entry.value),
                )
                .at(entry.line),
            ),
        }
    }
    if let Some(entry) = find_key(&pairs, "password_encryption") {
        if entry.value.trim().eq_ignore_ascii_case("md5") {
            findings.push(
                Finding::new(
                    Level::Warn,
                    "weak-password-encryption",
                    "password_encryption = md5 已不推荐，改成 scram-sha-256 并重置口令",
                )
                .at(entry.line),
            );
        }
    }
    for key in ["include", "include_if_exists", "include_dir"] {
        if let Some(entry) = find_key(&pairs, key) {
            findings.push(
                Finding::new(
                    Level::Info,
                    "include-not-expanded",
                    format!("{key} 指向的文件未纳入检查"),
                )
                .at(entry.line),
            );
        }
    }
    if commented_data_directory(&text) {
        findings.push(Finding::new(
            Level::Info,
            "data-directory-commented",
            "data_directory 在配置里被注释：Debian/Ubuntu 由 pg_ctlcluster 传入，属于正常",
        ));
    }
    Ok((settings, findings))
}

fn find_key<'a>(pairs: &'a [parse::Entry], key: &str) -> Option<&'a parse::Entry> {
    pairs.iter().find(|entry| parse::key_eq(&entry.key, key))
}

fn is_public_bind(value: &str) -> bool {
    let value = value.trim().trim_matches('\'');
    value == "*" || value == "0.0.0.0" || value == "::"
}

/// 注释行里出现 `data_directory`：配置未生效，但可能是发行版的正常形态。
fn commented_data_directory(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with('#') && trimmed.contains("data_directory")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str) -> (Vec<Setting>, Vec<Finding>) {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("postgresql.conf");
        std::fs::write(&path, text).expect("写配置");
        let instance = Instance::for_test(crate::dbstack::Engine::Postgres, path);
        inspect(&instance).expect("应能解析")
    }

    #[test]
    fn key_parameters_are_read_with_equals_and_quotes() {
        let (settings, _) =
            sample("port = 5432\nlisten_addresses = 'localhost'\nshared_buffers = 128MB\n");
        assert!(settings.iter().any(|s| s.key == "port"));
        assert!(settings
            .iter()
            .any(|s| s.key == "listen_addresses" && s.value == "localhost"));
        assert!(settings.iter().any(|s| s.key == "shared_buffers"));
    }

    #[test]
    fn a_wildcard_listen_is_a_warning() {
        let (_, findings) = sample("listen_addresses = '*'\n");
        assert!(findings.iter().any(|f| f.code == "public-bind"));
    }

    #[test]
    fn md5_encryption_is_flagged() {
        let (_, findings) = sample("password_encryption = md5\n");
        assert!(findings
            .iter()
            .any(|f| f.code == "weak-password-encryption"));
    }

    #[test]
    fn a_commented_data_directory_is_informational() {
        let (_, findings) = sample("#data_directory = '/var/lib/postgresql/16/main'\n");
        assert!(findings
            .iter()
            .any(|f| f.code == "data-directory-commented"));
        assert!(findings.iter().all(|f| f.level != Level::Error));
    }

    #[test]
    fn includes_are_reported_as_unexpanded() {
        let (_, findings) = sample("include = 'conf.d/extra.conf'\n");
        assert!(findings.iter().any(|f| f.code == "include-not-expanded"));
    }

    #[test]
    fn a_bad_port_is_an_error() {
        let (_, findings) = sample("port = 70000\n");
        assert!(findings
            .iter()
            .any(|f| f.code == "bad-port" && f.level == Level::Error));
    }
}
