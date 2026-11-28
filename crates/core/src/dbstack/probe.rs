//! 探测：实例发现、版本、PID、监听端口与连接数。
//!
//! 发现只按安装惯例列候选，二进制与配置同时存在才算一个实例；SQLite 没有固定位置，
//! 必须显式登记 `database`。连接数取端口上的 ESTABLISHED 连接，不连库、不需要凭据。

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::exec;
use crate::sockets;

use super::{Engine, Instance};

/// 版本探测的时限：各引擎的 `--version` 都是毫秒级，给足余量但不无限等。
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// 运行状态。
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub pid: Option<u32>,
    pub running: bool,
    /// 配置声明、且此刻确实在监听的端口。
    pub listening: Vec<u16>,
    /// 这些端口上的已建立连接数。
    pub connections: u32,
}

/// 按常见安装位置自动发现实例；只有二进制与配置同时存在才算数。
pub(super) fn discover() -> Vec<Instance> {
    let mut found: Vec<Instance> = Vec::new();
    for (engine, binary, config) in candidates() {
        if !binary.is_file() || !config.is_file() {
            continue;
        }
        if found
            .iter()
            .any(|item| item.binary.as_ref() == Some(&binary))
        {
            continue;
        }
        let name = unique_name(&found, engine.as_str());
        found.push(Instance {
            name,
            engine,
            binary: Some(binary),
            config: Some(config),
            datadir: None,
            port: None,
            socket: None,
            host: None,
            user: None,
            password_env: None,
            database: None,
            process: None,
            configured: false,
            problem: None,
        });
    }
    found
}

/// 候选清单：先系统安装惯例，再 PATH 里能找到的同名程序。
fn candidates() -> Vec<(Engine, PathBuf, PathBuf)> {
    #[cfg(windows)]
    let table: &[(Engine, &str, &str)] = &[
        (
            Engine::Mysql,
            "C:/Program Files/MySQL/MySQL Server 8.0/bin/mysqld.exe",
            "C:/ProgramData/MySQL/MySQL Server 8.0/my.ini",
        ),
        (
            Engine::Mysql,
            "C:/Program Files/MySQL/MySQL Server 8.4/bin/mysqld.exe",
            "C:/ProgramData/MySQL/MySQL Server 8.4/my.ini",
        ),
        (Engine::Mysql, "C:/MySQL/mysqld.exe", "C:/MySQL/my.ini"),
        (
            Engine::MariaDb,
            "C:/Program Files/MariaDB 11.4/bin/mariadbd.exe",
            "C:/Program Files/MariaDB 11.4/data/my.ini",
        ),
        (
            Engine::Postgres,
            "C:/Program Files/PostgreSQL/17/bin/postgres.exe",
            "C:/Program Files/PostgreSQL/17/data/postgresql.conf",
        ),
        (
            Engine::Postgres,
            "C:/Program Files/PostgreSQL/16/bin/postgres.exe",
            "C:/Program Files/PostgreSQL/16/data/postgresql.conf",
        ),
        (
            Engine::Redis,
            "C:/Program Files/Redis/redis-server.exe",
            "C:/Program Files/Redis/redis.windows.conf",
        ),
        (
            Engine::Redis,
            "C:/redis/redis-server.exe",
            "C:/redis/redis.windows.conf",
        ),
    ];
    #[cfg(unix)]
    let table: &[(Engine, &str, &str)] = &[
        (Engine::Mysql, "/usr/sbin/mysqld", "/etc/mysql/my.cnf"),
        (Engine::Mysql, "/usr/bin/mysqld", "/etc/my.cnf"),
        (Engine::MariaDb, "/usr/sbin/mariadbd", "/etc/mysql/my.cnf"),
        (
            Engine::Postgres,
            "/usr/lib/postgresql/17/bin/postgres",
            "/etc/postgresql/17/main/postgresql.conf",
        ),
        (
            Engine::Postgres,
            "/usr/lib/postgresql/16/bin/postgres",
            "/etc/postgresql/16/main/postgresql.conf",
        ),
        (
            Engine::Postgres,
            "/usr/lib/postgresql/15/bin/postgres",
            "/etc/postgresql/15/main/postgresql.conf",
        ),
        (
            Engine::Postgres,
            "/usr/lib/postgresql/14/bin/postgres",
            "/etc/postgresql/14/main/postgresql.conf",
        ),
        (
            Engine::Postgres,
            "/usr/local/pgsql/bin/postgres",
            "/usr/local/pgsql/data/postgresql.conf",
        ),
        (
            Engine::Mysql,
            "/opt/homebrew/opt/mysql/bin/mysqld",
            "/opt/homebrew/etc/my.cnf",
        ),
        (
            Engine::Postgres,
            "/opt/homebrew/opt/postgresql@16/bin/postgres",
            "/opt/homebrew/var/postgresql@16/postgresql.conf",
        ),
        (
            Engine::Redis,
            "/usr/bin/redis-server",
            "/etc/redis/redis.conf",
        ),
        (
            Engine::Redis,
            "/opt/homebrew/bin/redis-server",
            "/opt/homebrew/etc/redis.conf",
        ),
    ];
    let mut out = Vec::new();
    for (engine, binary, config) in table {
        push(
            &mut out,
            *engine,
            PathBuf::from(*binary),
            PathBuf::from(*config),
        );
    }
    for (engine, program) in [
        (Engine::Mysql, "mysqld"),
        (Engine::MariaDb, "mariadbd"),
        (Engine::Postgres, "postgres"),
        (Engine::Redis, "redis-server"),
    ] {
        let Some(binary) = exec::find_in_path(program) else {
            continue;
        };
        push(&mut out, engine, binary, default_config(engine));
    }
    out
}

/// PATH 命中时按平台惯例给一个配置文件位置：存在才算实例，猜错不会产生条目。
fn default_config(engine: Engine) -> PathBuf {
    #[cfg(windows)]
    let path = match engine {
        Engine::Mysql => "C:/ProgramData/MySQL/MySQL Server 8.0/my.ini",
        Engine::MariaDb => "C:/Program Files/MariaDB 11.4/data/my.ini",
        Engine::Postgres => "C:/Program Files/PostgreSQL/16/data/postgresql.conf",
        Engine::Redis => "C:/Program Files/Redis/redis.windows.conf",
        Engine::Sqlite => "",
    };
    #[cfg(unix)]
    let path = match engine {
        Engine::Mysql | Engine::MariaDb => "/etc/mysql/my.cnf",
        Engine::Postgres => "/etc/postgresql/16/main/postgresql.conf",
        Engine::Redis => "/etc/redis/redis.conf",
        Engine::Sqlite => "",
    };
    PathBuf::from(path)
}

fn push(
    out: &mut Vec<(Engine, PathBuf, PathBuf)>,
    engine: Engine,
    binary: PathBuf,
    config: PathBuf,
) {
    if out.iter().any(|(_, known, _)| known == &binary) {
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

/// 读版本号。四种引擎的自述格式各不相同：
/// - MySQL / MariaDB：`mysqld  Ver 8.0.36 for Linux on x86_64`
/// - PostgreSQL：`postgres (PostgreSQL) 16.2`
/// - Redis：`Redis server v=7.2.4 sha=...`
/// - SQLite：`3.45.1 2024-01-30 ...`（客户端自述）
pub(super) fn version(instance: &Instance) -> Option<String> {
    let program = instance
        .binary
        .clone()
        .or_else(|| {
            instance
                .engine
                .server_program()
                .and_then(exec::find_in_path)
        })
        .or_else(|| exec::find_in_path(instance.engine.client_program()))?;
    let outcome = exec::exec(&program, ["--version"], VERSION_TIMEOUT).ok()?;
    if !outcome.succeeded() {
        return None;
    }
    parse_version(instance.engine, &outcome.text)
}

/// 从版本输出里取出数字部分。
#[must_use]
pub fn parse_version(engine: Engine, text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    match engine {
        Engine::Mysql | Engine::MariaDb => {
            let (_, rest) = line.split_once("Ver ")?;
            Some(rest.split_whitespace().next()?.to_string())
        }
        Engine::Postgres => line
            .split_whitespace()
            .find(|token| token.starts_with(|ch: char| ch.is_ascii_digit()))
            .map(str::to_string),
        Engine::Redis => line
            .split_whitespace()
            .find_map(|token| token.strip_prefix("v="))
            .map(str::to_string),
        Engine::Sqlite => Some(line.split_whitespace().next()?.to_string()),
    }
}

/// 运行状态：PID 文件有效或配置端口在监听都算在跑；SQLite 没有进程与端口。
pub(super) fn status(instance: &Instance, config_ports: &[u16]) -> Status {
    if !instance.engine.has_server() {
        return Status::default();
    }
    let mut ports: Vec<u16> = Vec::new();
    for port in instance
        .port
        .into_iter()
        .chain(config_ports.iter().copied())
    {
        if port != 0 && !ports.contains(&port) {
            ports.push(port);
        }
    }
    if ports.is_empty() {
        if let Some(port) = instance.engine.default_port() {
            ports.push(port);
        }
    }
    let listening: Vec<u16> = ports
        .iter()
        .copied()
        .filter(|port| sockets::is_listening(*port))
        .collect();
    let counts = sockets::established_counts();
    let connections = ports
        .iter()
        .filter_map(|port| counts.get(port))
        .copied()
        .sum();
    let pid = pid_of(instance).filter(|pid| sockets::process_name(*pid).is_some());
    Status {
        pid,
        running: pid.is_some() || !listening.is_empty(),
        listening,
        connections,
    }
}

/// PID 文件候选：数据目录下的惯例名字优先，再补系统包管理器常见位置。
fn pid_candidates(instance: &Instance) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = instance.datadir.as_deref() {
        let name = match instance.engine {
            Engine::Postgres => Some("postmaster.pid"),
            Engine::Mysql | Engine::MariaDb => Some("mysqld.pid"),
            Engine::Redis => Some("redis.pid"),
            Engine::Sqlite => None,
        };
        if let Some(name) = name {
            out.push(dir.join(name));
        }
    }
    #[cfg(unix)]
    {
        out.push(PathBuf::from("/run/mysqld/mysqld.pid"));
        out.push(PathBuf::from("/var/run/mysqld/mysqld.pid"));
        out.push(PathBuf::from("/run/redis/redis-server.pid"));
        out.push(PathBuf::from("/var/run/redis/redis-server.pid"));
        out.push(PathBuf::from("/run/redis/redis.pid"));
    }
    out
}

/// PID 文件可能只有一行（MySQL / Redis），也可能首行是 PID、后续是元信息（PostgreSQL）。
fn pid_of(instance: &Instance) -> Option<u32> {
    for path in pid_candidates(instance) {
        if let Some(pid) = read_pid(&path) {
            return Some(pid);
        }
    }
    let dir = instance.datadir.as_deref()?;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "pid") {
            if let Some(pid) = read_pid(&path) {
                return Some(pid);
            }
        }
    }
    None
}

fn read_pid(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let first = text.lines().next()?.trim();
    first.parse::<u32>().ok().filter(|pid| *pid > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_engine_s_own_version_wording_is_understood() {
        assert_eq!(
            parse_version(
                Engine::Mysql,
                "mysqld  Ver 8.0.36 for Linux on x86_64 (MySQL Community Server - GPL)\n"
            ),
            Some("8.0.36".to_string())
        );
        assert_eq!(
            parse_version(
                Engine::MariaDb,
                "mariadbd  Ver 10.11.6-MariaDB for debian\n"
            ),
            Some("10.11.6-MariaDB".to_string())
        );
        assert_eq!(
            parse_version(Engine::Postgres, "postgres (PostgreSQL) 16.2\n"),
            Some("16.2".to_string())
        );
        assert_eq!(
            parse_version(
                Engine::Redis,
                "Redis server v=7.2.4 sha=00000000:0 malloc=libc\n"
            ),
            Some("7.2.4".to_string())
        );
        assert_eq!(
            parse_version(Engine::Sqlite, "3.45.1 2024-01-30 16:01:20\n"),
            Some("3.45.1".to_string())
        );
        assert_eq!(parse_version(Engine::Redis, ""), None);
    }

    #[test]
    fn a_pid_file_is_read_from_its_first_line() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("postmaster.pid");
        std::fs::write(&path, "4321\n/var/lib/postgresql/16/main\n1700000000\n").expect("写 pid");
        assert_eq!(read_pid(&path), Some(4321));
        std::fs::write(&path, "not-a-pid\n").expect("写坏 pid");
        assert_eq!(read_pid(&path), None);
        assert_eq!(read_pid(&dir.path().join("missing.pid")), None);
    }

    #[test]
    fn discovery_names_stay_unique() {
        let mut found = Vec::new();
        let base = Instance {
            name: "mysql".to_string(),
            engine: Engine::Mysql,
            binary: Some(PathBuf::from("/a/mysqld")),
            config: Some(PathBuf::from("/a/my.cnf")),
            datadir: None,
            port: None,
            socket: None,
            host: None,
            user: None,
            password_env: None,
            database: None,
            process: None,
            configured: false,
            problem: None,
        };
        assert_eq!(unique_name(&found, "mysql"), "mysql");
        found.push(base);
        assert_eq!(unique_name(&found, "mysql"), "mysql-2");
    }

    #[test]
    fn sqlite_has_no_running_state() {
        let instance = Instance::for_test(Engine::Sqlite, PathBuf::new());
        let status = status(&instance, &[]);
        assert!(!status.running);
        assert_eq!(status.pid, None);
        assert!(status.listening.is_empty());
    }
}
