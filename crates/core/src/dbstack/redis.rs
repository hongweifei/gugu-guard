//! Redis 的 `redis.conf` 巡检：监听面、鉴权、内存上限与持久化。

use super::parse;
use super::{Finding, Instance, Level, Setting};

const COMMENT: &[char] = &['#'];

/// 详情页展示的关键参数；`requirepass` 单独处理，不回显口令。
const KEYS: &[&str] = &[
    "port",
    "bind",
    "protected-mode",
    "timeout",
    "maxclients",
    "maxmemory",
    "maxmemory-policy",
    "appendonly",
    "save",
    "dir",
    "dbfilename",
    "unixsocket",
    "logfile",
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
    let password = find_key(&pairs, "requirepass");
    if let Some(entry) = password {
        // 面板只显示「已设置」，口令本身不出配置、不出接口。
        settings.push(Setting {
            key: "requirepass".to_string(),
            value: "已设置（不回显）".to_string(),
            line: entry.line,
            section: None,
        });
        findings.push(
            Finding::new(
                Level::Info,
                "password-required",
                "已开启口令鉴权；口令可用 password_env 指向环境变量，避免写进配置",
            )
            .at(entry.line),
        );
    }

    if let Some(entry) = find_key(&pairs, "port") {
        match entry.value.trim().parse::<u16>() {
            Ok(0) => findings.push(
                Finding::new(
                    Level::Error,
                    "bad-port",
                    "port 不能为 0；Redis 用 0 关闭 TCP",
                )
                .at(entry.line),
            ),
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

    let bind = find_key(&pairs, "bind").map(|entry| (entry.value.as_str(), entry.line));
    let protected = find_key(&pairs, "protected-mode")
        .map(|entry| entry.value.trim().eq_ignore_ascii_case("yes"));
    let open_bind = bind.is_some_and(|(value, _)| is_public_bind(value));
    if open_bind && password.is_none() && protected == Some(false) {
        let line = bind.map(|(_, line)| line);
        findings.push(
            Finding::new(
                Level::Error,
                "open-without-auth",
                "bind 对所有地址开放、protected-mode 关闭且没有 requirepass：任何人都能读写这个实例",
            )
            .at_opt(line),
        );
    } else if open_bind {
        let line = bind.map(|(_, line)| line);
        findings.push(
            Finding::new(
                Level::Warn,
                "public-bind",
                "bind 对所有地址开放，确认前面有防火墙",
            )
            .at_opt(line),
        );
    }

    if let Some(entry) = find_key(&pairs, "maxmemory") {
        if parse::parse_size(&entry.value).is_none() {
            findings.push(
                Finding::new(
                    Level::Warn,
                    "bad-size",
                    format!("maxmemory「{}」不是可识别的容量", entry.value),
                )
                .at(entry.line),
            );
        }
    }
    if let Some(entry) = find_key(&pairs, "maxclients") {
        match entry.value.trim().parse::<u32>() {
            Ok(0) => findings.push(
                Finding::new(Level::Error, "bad-maxclients", "maxclients 不能为 0").at(entry.line),
            ),
            Ok(_) => {}
            Err(_) => findings.push(
                Finding::new(
                    Level::Error,
                    "bad-maxclients",
                    format!("maxclients「{}」不是整数", entry.value),
                )
                .at(entry.line),
            ),
        }
    }
    if let Some(entry) = find_key(&pairs, "dir") {
        let resolved = super::resolve_relative(path, &entry.value);
        if !resolved.is_dir() {
            findings.push(
                Finding::new(
                    Level::Warn,
                    "dir-missing",
                    format!("数据目录 {} 不存在", resolved.display()),
                )
                .at(entry.line),
            );
        }
    }
    if find_key(&pairs, "daemonize")
        .is_some_and(|entry| entry.value.trim().eq_ignore_ascii_case("yes"))
    {
        findings.push(Finding::new(
            Level::Info,
            "daemonize-enabled",
            "daemonize yes 会自行转入后台；由进程守护启动时保持 no 才能看到退出码",
        ));
    }
    for entry in &pairs {
        if parse::key_eq(&entry.key, "include") {
            findings.push(
                Finding::new(
                    Level::Info,
                    "include-not-expanded",
                    "include 指向的文件未纳入检查",
                )
                .at(entry.line),
            );
        }
    }
    Ok((settings, findings))
}

fn find_key<'a>(pairs: &'a [parse::Entry], key: &str) -> Option<&'a parse::Entry> {
    pairs.iter().find(|entry| parse::key_eq(&entry.key, key))
}

/// `bind 0.0.0.0`、`bind *`、`bind ::` 都视为对所有地址开放。
fn is_public_bind(value: &str) -> bool {
    value
        .split_whitespace()
        .any(|part| part == "0.0.0.0" || part == "*" || part == "::" || part == "::0")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str) -> (Vec<Setting>, Vec<Finding>) {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("redis.conf");
        std::fs::write(&path, text).expect("写配置");
        let instance = Instance::for_test(crate::dbstack::Engine::Redis, path);
        inspect(&instance).expect("应能解析")
    }

    #[test]
    fn the_password_is_shown_as_set_but_never_echoed() {
        let (settings, findings) = sample("requirepass hunter2\n");
        assert!(!settings.iter().any(|s| s.value.contains("hunter2")));
        assert!(settings.iter().any(|s| s.key == "requirepass"));
        assert!(findings.iter().any(|f| f.code == "password-required"));
    }

    #[test]
    fn an_open_instance_without_auth_is_an_error() {
        let (_, findings) = sample("bind 0.0.0.0\nprotected-mode no\n");
        assert!(findings
            .iter()
            .any(|f| f.code == "open-without-auth" && f.level == Level::Error));
    }

    #[test]
    fn an_open_instance_with_auth_is_only_a_warning() {
        let (_, findings) = sample("bind 0.0.0.0\nprotected-mode no\nrequirepass s3cret\n");
        assert!(findings.iter().any(|f| f.code == "public-bind"));
        assert!(findings.iter().all(|f| f.code != "open-without-auth"));
    }

    #[test]
    fn memory_limits_accept_redis_units() {
        let (_, findings) = sample("maxmemory 256mb\n");
        assert!(findings.iter().all(|f| f.code != "bad-size"));
        let (_, findings) = sample("maxmemory 256xb\n");
        assert!(findings.iter().any(|f| f.code == "bad-size"));
    }

    #[test]
    fn a_missing_dir_is_reported() {
        let (_, findings) = sample("dir /nonexistent/gugu-redis\n");
        assert!(findings.iter().any(|f| f.code == "dir-missing"));
    }

    #[test]
    fn daemonize_is_informational() {
        let (_, findings) = sample("daemonize yes\n");
        assert!(findings.iter().any(|f| f.code == "daemonize-enabled"));
    }
}
