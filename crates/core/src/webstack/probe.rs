//! 探测：二进制与配置文件的常见位置、版本、PID 与监听端口。
//!
//! 未在配置里登记任何实例时按这些位置扫一遍：读能力零配置即可用，
//! 写能力仍要显式配置并打开 `daemon.webstack.write`。

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::sockets;

use super::{run, Engine, Instance};

/// 版本探测的时限：nginx -v 与 caddy version 都是毫秒级，给足余量但不无限等。
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// 运行状态。
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub pid: Option<u32>,
    pub running: bool,
    /// 配置里声明、且此刻确实在监听的端口。
    pub listening: Vec<u16>,
}

/// 按常见安装位置自动发现实例；只有二进制与配置同时存在才算数。
#[must_use]
pub fn discover() -> Vec<Instance> {
    let mut found: Vec<Instance> = Vec::new();
    for (engine, binary, config) in candidates() {
        if !binary.is_file() || !config.is_file() {
            continue;
        }
        let name = unique_name(&found, engine.as_str());
        found.push(Instance {
            name,
            engine,
            binary,
            config,
            admin: None,
            configured: false,
            problem: None,
        });
    }
    found
}

/// 候选清单：先系统包管理器的标准位置，再 PATH 里能找到的同名程序。
fn candidates() -> Vec<(Engine, PathBuf, PathBuf)> {
    let mut out: Vec<(Engine, PathBuf, PathBuf)> = Vec::new();
    #[cfg(windows)]
    {
        for (binary, config) in [
            ("C:/nginx/nginx.exe", "C:/nginx/conf/nginx.conf"),
            ("C:/openresty/nginx.exe", "C:/openresty/conf/nginx.conf"),
            (
                "C:/Program Files/nginx/nginx.exe",
                "C:/Program Files/nginx/conf/nginx.conf",
            ),
            ("C:/caddy/caddy.exe", "C:/caddy/Caddyfile"),
        ] {
            push(
                &mut out,
                Engine::Nginx,
                PathBuf::from(binary),
                PathBuf::from(config),
            );
        }
    }
    #[cfg(unix)]
    {
        for (engine, binary, config) in [
            (Engine::Nginx, "/usr/sbin/nginx", "/etc/nginx/nginx.conf"),
            (
                Engine::Nginx,
                "/usr/local/nginx/sbin/nginx",
                "/usr/local/nginx/conf/nginx.conf",
            ),
            (
                Engine::OpenResty,
                "/usr/local/openresty/nginx/sbin/nginx",
                "/usr/local/openresty/nginx/conf/nginx.conf",
            ),
            (
                Engine::Nginx,
                "/opt/homebrew/bin/nginx",
                "/opt/homebrew/etc/nginx/nginx.conf",
            ),
            (Engine::Caddy, "/usr/bin/caddy", "/etc/caddy/Caddyfile"),
            (
                Engine::Caddy,
                "/usr/local/bin/caddy",
                "/etc/caddy/Caddyfile",
            ),
        ] {
            push(
                &mut out,
                engine,
                PathBuf::from(binary),
                PathBuf::from(config),
            );
        }
    }
    // PATH 里的同名程序：配置按安装惯例放在二进制旁边的 conf/ 或同级。
    for (engine, program) in [(Engine::Nginx, "nginx"), (Engine::Caddy, "caddy")] {
        let Some(binary) = find_in_path(program) else {
            continue;
        };
        let dir = binary.parent().unwrap_or(Path::new("."));
        let config = if engine.is_nginx_family() {
            dir.join("conf/nginx.conf")
        } else {
            dir.join("Caddyfile")
        };
        push(&mut out, engine, binary, config);
    }
    out
}

fn push(
    out: &mut Vec<(Engine, PathBuf, PathBuf)>,
    engine: Engine,
    binary: PathBuf,
    config: PathBuf,
) {
    if out
        .iter()
        .any(|(_, known_binary, _)| known_binary == &binary)
    {
        return;
    }
    out.push((engine, binary, config));
}

/// 名字取引擎名；同名再出现时依次加序号，保证接口路径稳定可引用。
fn unique_name(found: &[Instance], base: &str) -> String {
    if !found.iter().any(|item| item.name == base) {
        return base.to_string();
    }
    for index in 2.. {
        let candidate = format!("{base}-{index}");
        if !found.iter().any(|item| item.name == candidate) {
            return candidate;
        }
    }
    unreachable!("序号递增必然能找到空位")
}

/// 在 PATH 里找可执行文件；Windows 补 `.exe` 后缀。
fn find_in_path(program: &str) -> Option<PathBuf> {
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

/// 读版本号：nginx 与 OpenResty 用 `-v`（输出在 stderr），Caddy 用 `version`。
#[must_use]
pub fn version(instance: &Instance) -> Option<String> {
    let exec = if instance.engine.is_nginx_family() {
        run::exec(&instance.binary, ["-v"], VERSION_TIMEOUT)
    } else {
        run::exec(&instance.binary, ["version"], VERSION_TIMEOUT)
    }
    .ok()?;
    if !exec.succeeded() {
        return None;
    }
    parse_version(instance.engine, &exec.text)
}

/// 从版本输出里取出数字部分。
///
/// nginx：`nginx version: nginx/1.25.3` 或 `nginx version: openresty/1.21.4.1`；
/// caddy：`v2.7.6 h1:xxxx`。
#[must_use]
pub fn parse_version(engine: Engine, text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    if engine.is_nginx_family() {
        let token = line.split_whitespace().find(|token| token.contains('/'))?;
        let version = token.split_once('/')?.1.trim();
        return (!version.is_empty()).then(|| version.to_string());
    }
    let token = line.split_whitespace().next()?;
    let version = token.trim_start_matches('v');
    (!version.is_empty() && version.chars().any(|ch| ch.is_ascii_digit()))
        .then(|| version.to_string())
}

/// 运行状态：PID 文件有效或配置里的端口正在监听都算在跑。
#[must_use]
pub fn status(instance: &Instance) -> Status {
    let ports = declared_ports(instance);
    let listening: Vec<u16> = ports
        .iter()
        .copied()
        .filter(|port| sockets::is_listening(*port))
        .collect();
    let pid = pid_of(instance).filter(|pid| sockets::process_name(*pid).is_some());
    Status {
        pid,
        running: pid.is_some() || !listening.is_empty(),
        listening,
    }
}

/// 配置里声明的监听端口：解析成功才取，解析失败不影响 PID 判定。
fn declared_ports(instance: &Instance) -> Vec<u16> {
    let Ok(parsed) = super::parse(instance) else {
        return Vec::new();
    };
    let mut ports = Vec::new();
    for site in &parsed.sites {
        for listen in &site.listen {
            if let Some(port) = listen_port(listen) {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
    }
    ports
}

/// 从 `listen` 参数里取端口：`80`、`*:80`、`127.0.0.1:8080`、`[::]:443 ssl`。
/// `unix:/path` 没有端口，返回 None；只写地址不写端口按 80 处理。
#[must_use]
pub fn listen_port(listen: &str) -> Option<u16> {
    let first = listen.split_whitespace().next()?;
    if first.starts_with("unix:") {
        return None;
    }
    if let Ok(port) = first.parse::<u16>() {
        return Some(port);
    }
    if let Some((_, port)) = first.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            return Some(port);
        }
    }
    Some(80)
}

/// PID 文件候选：配置里的 `pid` 指令优先，其次是安装惯例。
fn pid_of(instance: &Instance) -> Option<u32> {
    for path in pid_candidates(instance) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(pid) = text.trim().parse::<u32>().ok().filter(|pid| *pid > 0) {
            return Some(pid);
        }
    }
    None
}

fn pid_candidates(instance: &Instance) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(&instance.config) {
        if let Some(path) = pid_directive(&text) {
            out.push(resolve(&instance.config, &path));
        }
    }
    let dir = instance
        .config
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    out.push(dir.join("logs/nginx.pid"));
    out.push(dir.join("nginx.pid"));
    #[cfg(unix)]
    {
        out.push(PathBuf::from("/run/nginx.pid"));
        out.push(PathBuf::from("/var/run/nginx.pid"));
    }
    out
}

/// 主配置顶层的 `pid` 指令：逐行找，跳过注释。
fn pid_directive(text: &str) -> Option<String> {
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("pid") else {
            continue;
        };
        if !rest.starts_with([' ', '\t']) {
            continue;
        }
        let value = rest.trim().trim_end_matches(';').trim();
        if !value.is_empty() {
            return Some(value.trim_matches('"').to_string());
        }
    }
    None
}

/// 相对路径按主配置所在目录解析。
fn resolve(config: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        return path;
    }
    config.parent().map(|dir| dir.join(&path)).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_taken_from_each_tool_s_own_wording() {
        assert_eq!(
            parse_version(Engine::Nginx, "nginx version: nginx/1.25.3\n"),
            Some("1.25.3".to_string())
        );
        assert_eq!(
            parse_version(Engine::OpenResty, "nginx version: openresty/1.21.4.1\n"),
            Some("1.21.4.1".to_string())
        );
        assert_eq!(
            parse_version(Engine::Caddy, "v2.7.6 h1:abcdef\n"),
            Some("2.7.6".to_string())
        );
        assert_eq!(parse_version(Engine::Nginx, ""), None);
    }

    #[test]
    fn listen_forms_all_yield_a_port() {
        assert_eq!(listen_port("80"), Some(80));
        assert_eq!(listen_port("*:8080"), Some(8080));
        assert_eq!(listen_port("127.0.0.1:9000"), Some(9000));
        assert_eq!(listen_port("[::]:443 ssl"), Some(443));
        assert_eq!(listen_port("unix:/run/gugu.sock"), None);
        assert_eq!(listen_port("127.0.0.1"), Some(80));
    }

    #[test]
    fn the_pid_directive_is_read_from_the_main_config_only() {
        let text =
            "# pid /tmp/comment.pid;\npid /run/gugu-nginx.pid;\nhttp {\n  pid /tmp/inner.pid;\n}\n";
        assert_eq!(pid_directive(text), Some("/run/gugu-nginx.pid".to_string()));
        assert_eq!(pid_directive("worker_processes 2;\n"), None);
    }

    #[test]
    fn discovery_names_are_unique() {
        let base = Instance {
            name: "nginx".to_string(),
            engine: Engine::Nginx,
            binary: PathBuf::from("/a/nginx"),
            config: PathBuf::from("/a/nginx.conf"),
            admin: None,
            configured: false,
            problem: None,
        };
        assert_eq!(unique_name(std::slice::from_ref(&base), "nginx"), "nginx-2");
        let mut second = base.clone();
        second.name = "nginx-2".to_string();
        assert_eq!(unique_name(&[base, second], "nginx"), "nginx-3");
    }
}
