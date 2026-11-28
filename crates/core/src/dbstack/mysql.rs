//! MySQL / MariaDB 的 `my.cnf` 巡检：关键参数、监听面、危险开关与明文口令。

use std::path::Path;

use super::parse;
use super::{Finding, Instance, Level, Setting};

/// my.cnf 同时接受 `#` 与 `;` 两种注释。
const COMMENT: &[char] = &['#', ';'];

/// 详情页展示的关键参数，按这个顺序出现在面板上。
const KEYS: &[&str] = &[
    "port",
    "bind-address",
    "datadir",
    "socket",
    "pid-file",
    "log-error",
    "max_connections",
    "innodb_buffer_pool_size",
    "character-set-server",
    "collation-server",
];

pub(super) fn inspect(instance: &Instance) -> Result<(Vec<Setting>, Vec<Finding>), String> {
    let path = instance
        .config
        .as_deref()
        .ok_or_else(|| "缺少配置路径".to_string())?;
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读取 {} 失败: {error}", path.display()))?;
    let ini = parse::parse_ini(&text, COMMENT);

    let section = if ini.section("mysqld").is_some() {
        Some("mysqld")
    } else if ini.section("server").is_some() {
        Some("server")
    } else {
        None
    };

    let mut settings = Vec::new();
    for key in KEYS {
        if let Some(entry) = ini.lookup(section, key) {
            settings.push(Setting::from_entry(entry, section));
        }
    }

    let mut findings = Vec::new();
    if section.is_none() {
        findings.push(Finding::new(
            Level::Warn,
            "no-server-section",
            "配置里没有 [mysqld] 段，服务端参数可能来自被包含的文件",
        ));
    }
    if let Some(entry) = ini.lookup(section, "port") {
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
    if let Some(entry) = ini.lookup(section, "bind-address") {
        if is_public_bind(&entry.value) {
            findings.push(
                Finding::new(
                    Level::Warn,
                    "public-bind",
                    "bind-address 对所有地址开放，确认前面有防火墙",
                )
                .at(entry.line),
            );
        }
    }
    if let Some(entry) = ini.lookup(section, "datadir") {
        check_dir(path, &entry.value, entry.line, &mut findings);
    }
    if let Some(entry) = find_key(&ini, "skip-grant-tables") {
        findings.push(
            Finding::new(
                Level::Error,
                "skip-grant-tables",
                "skip-grant-tables 关闭权限校验，任何人都能登录；确认这是临时排障",
            )
            .at(entry.line),
        );
    }
    if let Some(entry) = find_key(&ini, "password").or_else(|| find_key(&ini, "passwd")) {
        findings.push(
            Finding::new(
                Level::Warn,
                "plaintext-password",
                "配置里写了口令；改用 password_env 指向环境变量",
            )
            .at(entry.line),
        );
    }
    if let Some(entry) = ini.lookup(section, "innodb_buffer_pool_size") {
        if parse::parse_size(&entry.value).is_none() {
            findings.push(
                Finding::new(
                    Level::Warn,
                    "bad-size",
                    format!("innodb_buffer_pool_size「{}」不是可识别的容量", entry.value),
                )
                .at(entry.line),
            );
        }
    }
    if let Some(entry) = ini.lookup(section, "max_connections") {
        match entry.value.trim().parse::<u32>() {
            Ok(0) => findings.push(
                Finding::new(
                    Level::Error,
                    "bad-max-connections",
                    "max_connections 不能为 0",
                )
                .at(entry.line),
            ),
            Ok(value) if value > 100_000 => findings.push(
                Finding::new(
                    Level::Warn,
                    "max-connections-high",
                    format!("max_connections = {value} 远超常见规模，确认内存能支撑"),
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
    for (entry, _) in ini.entries() {
        if entry.key.starts_with('!') {
            findings.push(
                Finding::new(
                    Level::Info,
                    "include-not-expanded",
                    "配置用了 !include，被包含的文件未纳入检查",
                )
                .at(entry.line),
            );
        }
    }
    Ok((settings, findings))
}

fn find_key<'a>(ini: &'a parse::Ini, key: &str) -> Option<&'a parse::Entry> {
    ini.entries()
        .into_iter()
        .find(|(entry, _)| parse::key_eq(&entry.key, key))
        .map(|(entry, _)| entry)
}

/// 绑定地址为空串或通配地址都视为对所有网卡开放。
fn is_public_bind(value: &str) -> bool {
    let value = value.trim();
    value.is_empty() || value == "0.0.0.0" || value == "*" || value == "::"
}

/// 绝对路径的数据目录要真实存在；相对路径按配置文件所在目录解析。
fn check_dir(config: &Path, value: &str, line: usize, findings: &mut Vec<Finding>) {
    let resolved = super::resolve_relative(config, value);
    if !resolved.is_dir() {
        findings.push(
            Finding::new(
                Level::Warn,
                "datadir-missing",
                format!("数据目录 {} 不存在", resolved.display()),
            )
            .at(line),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str) -> (Vec<Setting>, Vec<Finding>) {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("my.cnf");
        std::fs::write(&path, text).expect("写配置");
        let instance = Instance::for_test(crate::dbstack::Engine::Mysql, path);
        inspect(&instance).expect("应能解析")
    }

    #[test]
    fn key_parameters_are_taken_from_the_server_section() {
        let (settings, findings) = sample("[mysqld]\nport = 3306\ninnodb_buffer_pool_size = 1G\n");
        assert!(settings
            .iter()
            .any(|s| s.key == "port" && s.value == "3306"));
        assert!(settings.iter().any(|s| s.key == "innodb_buffer_pool_size"));
        assert!(findings.iter().all(|f| f.level != Level::Error));
    }

    #[test]
    fn a_missing_server_section_is_a_warning() {
        let (_, findings) = sample("[client]\nuser = root\n");
        assert!(findings.iter().any(|f| f.code == "no-server-section"));
    }

    #[test]
    fn skip_grant_tables_is_an_error() {
        let (_, findings) = sample("[mysqld]\nskip-grant-tables\n");
        assert!(findings
            .iter()
            .any(|f| f.code == "skip-grant-tables" && f.level == Level::Error));
    }

    #[test]
    fn sizes_are_checked_with_the_shared_parser() {
        assert_eq!(parse::parse_size("1G"), Some(1024 * 1024 * 1024));
        let (_, findings) = sample("[mysqld]\ninnodb_buffer_pool_size = 1Q\n");
        assert!(findings.iter().any(|f| f.code == "bad-size"));
    }

    #[test]
    fn an_include_is_flagged_as_unexpanded() {
        let (_, findings) = sample("[mysqld]\n!include /etc/mysql/conf.d/extra.cnf\n");
        assert!(findings.iter().any(|f| f.code == "include-not-expanded"));
    }

    #[test]
    fn datadir_must_exist_when_absolute() {
        let (_, findings) = sample("[mysqld]\ndatadir = /nonexistent/gugu-datadir\n");
        assert!(findings.iter().any(|f| f.code == "datadir-missing"));
    }
}
