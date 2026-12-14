//! 备份与恢复：调用本机导出工具落一份快照，恢复时按引擎各自的方式装回去。
//!
//! 备份落盘到 `daemon.dbstack.backup_dir`，文件名由守护进程生成（`<实例>-<时间>.<扩展名>`），
//! 恢复只接受这个目录里属于该实例的文件——接口因此拿不到任意路径。
//!
//! 各引擎的导出与恢复方式：
//!
//! | 引擎 | 备份 | 恢复 |
//! | --- | --- | --- |
//! | MySQL / MariaDB | `mysqldump` 单库 | `mysql --execute="source …"` |
//! | PostgreSQL | `pg_dump` 单库 | `psql --file …` |
//! | Redis | `redis-cli --rdb`（触发 SAVE 后传回 RDB） | 不支持热替换，见 [`restore`] |
//! | SQLite | `VACUUM INTO`（一致快照） | 校验文件头后替换库文件 |
//!
//! 口令同样只经 `MYSQL_PWD` / `PGPASSWORD` / `REDISCLI_AUTH` 传入。

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::exec;

use super::{password_of, Engine, Instance};

/// 单次导出或恢复的时限：整库导出可能很久，给足余量。
const JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// 导出工具的回执只用于判断成败与给出原因，不需要全量输出。
const JOB_OUTPUT: usize = 8 * 1024;

/// 一份备份文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    /// 文件名，接口与恢复都以它为准。
    pub name: String,
    /// 绝对路径，正斜杠分隔。
    pub path: String,
    pub bytes: u64,
    /// 生成时间，RFC 3339（UTC）。
    pub at: String,
    pub engine: String,
}

/// 一次备份的结果：新文件与被保留策略清理掉的旧文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupOutcome {
    pub file: BackupFile,
    /// 因超出保留份数而删除的文件名。
    pub pruned: Vec<String>,
    pub elapsed_ms: u64,
}

/// 备份文件扩展名：一眼能看出内容形态。
fn extension(engine: Engine) -> &'static str {
    match engine {
        Engine::Mysql | Engine::MariaDb | Engine::Postgres => "sql",
        Engine::Redis => "rdb",
        Engine::Sqlite => "db",
    }
}

/// 生成一份备份并写进备份目录。
///
/// # Errors
/// 备份目录建不出来、导出工具缺失、导出失败或没有产生文件时返回原因。
pub(super) fn create(instance: &Instance, dir: &Path, keep: usize) -> crate::Result<BackupOutcome> {
    let started = std::time::Instant::now();
    std::fs::create_dir_all(dir).map_err(|error| {
        crate::GuguError::DbFailed(format!("建不了备份目录 {}: {error}", dir.display()))
    })?;
    let target = free_name(
        dir,
        &format!("{}-{}", instance.name, stamp(now())),
        extension(instance.engine),
    );

    let outcome = match instance.engine {
        Engine::Mysql | Engine::MariaDb => dump_mysql(instance, &target),
        Engine::Postgres => dump_postgres(instance, &target),
        Engine::Redis => dump_redis(instance, &target),
        Engine::Sqlite => dump_sqlite(instance, &target),
    };
    if let Err(error) = outcome {
        // 失败的半成品不留在目录里，免得和真实备份混在一起。
        let _ = std::fs::remove_file(&target);
        return Err(error);
    }

    let file = describe(instance, &target)?;
    let pruned = prune(dir, instance, keep).unwrap_or_default();
    Ok(BackupOutcome {
        file,
        pruned,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

/// 列出某实例的备份，新的在前。
///
/// # Errors
/// 备份目录不存在时当作没有备份，不作为错误。
pub(super) fn list(instance: &Instance, dir: &Path) -> crate::Result<Vec<BackupFile>> {
    let mut files = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(error) => {
            return Err(crate::GuguError::DbFailed(format!(
                "读不了备份目录 {}: {error}",
                dir.display()
            )))
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || !belongs_to(instance, &path) {
            continue;
        }
        if let Ok(file) = describe(instance, &path) {
            files.push(file);
        }
    }
    files.sort_by(|left, right| right.name.cmp(&left.name));
    Ok(files)
}

/// 用一份备份覆盖当前实例的数据。
///
/// # Errors
/// 备份文件名不在该实例的备份目录里、写开关关闭由调用方判断；恢复本身失败返回原因。
pub(super) fn restore(instance: &Instance, dir: &Path, name: &str) -> crate::Result<String> {
    // 先回答「这个引擎能不能在线恢复」，再谈文件在不在：能力限制与文件名无关。
    if instance.engine == Engine::Redis {
        return Err(redis_refusal(name));
    }
    let path = resolve(instance, dir, name)?;
    match instance.engine {
        Engine::Mysql | Engine::MariaDb => load_mysql(instance, &path),
        Engine::Postgres => load_postgres(instance, &path),
        Engine::Sqlite => load_sqlite(instance, &path),
        Engine::Redis => Err(redis_refusal(name)),
    }
}

/// Redis 的恢复方式只有「停库换文件再启动」，守护进程不代替运维做这一步。
fn redis_refusal(name: &str) -> crate::GuguError {
    crate::GuguError::BadRequest(format!(
        "Redis 不支持在线恢复：RDB 只在启动时读取，运行中的实例换了文件也不会生效。请手工把 {name} 覆盖到实例的 dir 目录下的 dump.rdb，再重启 redis 服务"
    ))
}

/// 删除一份备份。
///
/// # Errors
/// 文件名不属于该实例时拒绝；删除失败返回原因。
pub(super) fn remove(instance: &Instance, dir: &Path, name: &str) -> crate::Result<()> {
    let path = resolve(instance, dir, name)?;
    std::fs::remove_file(&path).map_err(|error| {
        crate::GuguError::DbFailed(format!("删除 {} 失败: {error}", path.display()))
    })
}

/// 按保留份数删掉最旧的备份，返回被删的文件名。
///
/// 只删真正属于该实例的文件：实例名可以带 `-`，`web` 不能把 `web-2` 的备份删掉。
fn prune(dir: &Path, instance: &Instance, keep: usize) -> crate::Result<Vec<String>> {
    let keep = keep.max(1);
    let mut names = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(names);
    };
    for entry in entries.flatten() {
        if !entry.path().is_file() || !belongs_to(instance, &entry.path()) {
            continue;
        }
        names.push(entry.file_name().to_string_lossy().to_string());
    }
    // 文件名里的时间戳是定长且字典序等于时间序，倒序即从新到旧。
    names.sort();
    names.reverse();
    let mut removed = Vec::new();
    for name in names.into_iter().skip(keep) {
        if std::fs::remove_file(dir.join(&name)).is_ok() {
            removed.push(name);
        }
    }
    Ok(removed)
}

/// 同一秒内连续备份会撞名：追加序号，保证每次备份都落成独立文件。
fn free_name(dir: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{extension}"));
    if !first.exists() {
        return first;
    }
    for index in 2..1000 {
        let candidate = dir.join(format!("{stem}-{index}.{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

/// 备份文件的元信息。
fn describe(instance: &Instance, path: &Path) -> crate::Result<BackupFile> {
    let meta = std::fs::metadata(path).map_err(|error| {
        crate::GuguError::DbFailed(format!("读不了 {}: {error}", path.display()))
    })?;
    let at = meta
        .modified()
        .ok()
        .map(|time| {
            let moment: chrono::DateTime<chrono::Utc> = time.into();
            moment.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .unwrap_or_default();
    Ok(BackupFile {
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default(),
        path: crate::config::path_to_forward_slashes(path),
        bytes: meta.len(),
        at,
        engine: instance.engine.as_str().to_string(),
    })
}

/// 只接受本实例的备份文件名：`<实例名>-<YYYYMMDD>-<HHMMSS>[-序号].<扩展名>`。
///
/// 时间戳必须完整匹配。实例名本身可以含 `-`，只比前缀会让 `web` 认领 `web-2` 的备份。
fn belongs_to(instance: &Instance, path: &Path) -> bool {
    let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
        return false;
    };
    let suffix = format!(".{}", extension(instance.engine));
    let Some(rest) = name
        .strip_prefix(&format!("{}-", instance.name))
        .and_then(|rest| rest.strip_suffix(&suffix))
    else {
        return false;
    };
    let mut parts = rest.split('-');
    let (Some(date), Some(time)) = (parts.next(), parts.next()) else {
        return false;
    };
    let digits = |value: &str, len: usize| {
        value.len() == len && value.bytes().all(|byte| byte.is_ascii_digit())
    };
    if !digits(date, 8) || !digits(time, 6) {
        return false;
    }
    parts.all(|extra| !extra.is_empty() && extra.bytes().all(|byte| byte.is_ascii_digit()))
}

/// 把请求里的文件名解析成备份目录里的路径。
fn resolve(instance: &Instance, dir: &Path, name: &str) -> crate::Result<PathBuf> {
    let path = dir.join(name);
    if name.is_empty() || name.contains(['/', '\\']) || !belongs_to(instance, &path) {
        return Err(crate::GuguError::DbPathDenied(name.to_string()));
    }
    if !path.is_file() {
        return Err(crate::GuguError::NotFound(format!(
            "备份 {name} 不在 {} 里",
            dir.display()
        )));
    }
    Ok(path)
}

// ── MySQL / MariaDB ──────────────────────────────────────

fn dump_mysql(instance: &Instance, target: &Path) -> crate::Result<()> {
    let database = database_of(instance, "mysqldump")?;
    let mut args = vec![format!(
        "--host={}",
        instance.host.as_deref().unwrap_or("127.0.0.1")
    )];
    if let Some(port) = instance.port.or_else(|| instance.engine.default_port()) {
        args.push(format!("--port={port}"));
    }
    if let Some(user) = &instance.user {
        args.push(format!("--user={user}"));
    }
    args.push("--single-transaction".to_string());
    args.push("--quick".to_string());
    args.push("--routines".to_string());
    args.push("--events".to_string());
    args.push("--default-character-set=utf8mb4".to_string());
    args.push(format!("--result-file={}", forward(target)));
    args.push(database);
    run_tool(instance, "mysqldump", &args)
}

fn load_mysql(instance: &Instance, source: &Path) -> crate::Result<String> {
    let database = database_of(instance, "恢复")?;
    let mut args = vec![format!(
        "--host={}",
        instance.host.as_deref().unwrap_or("127.0.0.1")
    )];
    if let Some(port) = instance.port.or_else(|| instance.engine.default_port()) {
        args.push(format!("--port={port}"));
    }
    if let Some(user) = &instance.user {
        args.push(format!("--user={user}"));
    }
    args.push(format!("--database={database}"));
    // `source` 是 mysql 客户端自己的命令：脚本内容不进命令行，也不经 shell。
    args.push(format!("--execute=source {}", forward(source)));
    run_tool(instance, "mysql", &args)?;
    Ok(format!("已用 {database} 的备份覆盖当前库"))
}

// ── PostgreSQL ───────────────────────────────────────────

fn dump_postgres(instance: &Instance, target: &Path) -> crate::Result<()> {
    let database = database_of(instance, "pg_dump")?;
    let mut args = vec![
        format!("--host={}", instance.host.as_deref().unwrap_or("127.0.0.1")),
        format!("--file={}", forward(target)),
        "--no-password".to_string(),
        "--clean".to_string(),
        "--if-exists".to_string(),
        format!("--dbname={database}"),
    ];
    if let Some(port) = instance.port.or_else(|| instance.engine.default_port()) {
        args.insert(1, format!("--port={port}"));
    }
    if let Some(user) = &instance.user {
        args.insert(1, format!("--username={user}"));
    }
    run_tool(instance, "pg_dump", &args)
}

fn load_postgres(instance: &Instance, source: &Path) -> crate::Result<String> {
    let database = database_of(instance, "恢复")?;
    let mut args = vec![
        format!("--host={}", instance.host.as_deref().unwrap_or("127.0.0.1")),
        format!("--file={}", forward(source)),
        "--no-psqlrc".to_string(),
        "--set=ON_ERROR_STOP=1".to_string(),
        format!("--dbname={database}"),
    ];
    if let Some(port) = instance.port.or_else(|| instance.engine.default_port()) {
        args.insert(1, format!("--port={port}"));
    }
    if let Some(user) = &instance.user {
        args.insert(1, format!("--username={user}"));
    }
    run_tool(instance, "psql", &args)?;
    Ok(format!("已用 {database} 的备份覆盖当前库"))
}

// ── Redis ────────────────────────────────────────────────

fn dump_redis(instance: &Instance, target: &Path) -> crate::Result<()> {
    let mut args = Vec::new();
    if let Some(socket) = &instance.socket {
        args.push("-s".to_string());
        args.push(socket.clone());
    } else {
        args.push("-h".to_string());
        args.push(instance.host.as_deref().unwrap_or("127.0.0.1").to_string());
        if let Some(port) = instance.port.or_else(|| instance.engine.default_port()) {
            args.push("-p".to_string());
            args.push(port.to_string());
        }
    }
    args.push("--no-auth-warning".to_string());
    // `--rdb` 让服务端先落盘，再把 RDB 传回本地文件；不需要 dir 目录可写。
    args.push("--rdb".to_string());
    args.push(forward(target));
    run_tool(instance, "redis-cli", &args)
}

// ── SQLite ───────────────────────────────────────────────

fn dump_sqlite(instance: &Instance, target: &Path) -> crate::Result<()> {
    let database =
        super::sqlite::database_path(instance).map_err(crate::error::GuguError::DbFailed)?;
    // VACUUM INTO 生成一致快照，且不会像直接复制那样漏掉 WAL 里的改动。
    let statement = sqlite_vacuum_statement(target);
    run_tool(instance, "sqlite3", &[forward(&database), statement])?;
    if !target.is_file() {
        return Err(crate::GuguError::DbFailed(format!(
            "导出没有生成 {}",
            target.display()
        )));
    }
    Ok(())
}

/// `VACUUM INTO` 的语句：路径写进 SQL 字符串，单引号要按 SQL 规则双写。
fn sqlite_vacuum_statement(target: &Path) -> String {
    let path = forward(target).replace('\'', "''");
    format!("VACUUM INTO '{path}';")
}

/// 只读文件头 16 字节判断是不是 SQLite 3 库；恢复几个 GB 的备份不该整份读进内存。
fn is_sqlite_database(path: &Path) -> crate::Result<bool> {
    use std::io::Read;

    let mut header = [0u8; 16];
    let mut file = std::fs::File::open(path).map_err(|error| {
        crate::GuguError::DbFailed(format!("读不了 {}: {error}", path.display()))
    })?;
    let mut read = 0;
    while read < header.len() {
        match file.read(&mut header[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) => {
                return Err(crate::GuguError::DbFailed(format!(
                    "读不了 {}: {error}",
                    path.display()
                )))
            }
        }
    }
    Ok(read == header.len() && &header == b"SQLite format 3\0")
}

fn load_sqlite(instance: &Instance, source: &Path) -> crate::Result<String> {
    let database =
        super::sqlite::database_path(instance).map_err(crate::error::GuguError::DbFailed)?;
    if !is_sqlite_database(source)? {
        return Err(crate::GuguError::DbFailed(format!(
            "{} 不是 SQLite 3 数据库",
            source.display()
        )));
    }

    // 先把现有库留一份退路，再原子替换：中途失败时原文件仍在。
    let rollback = database.with_file_name(format!(
        "{}.pre-restore-{}",
        database
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "database".to_string()),
        stamp(now())
    ));
    if database.is_file() {
        std::fs::copy(&database, &rollback)
            .map_err(|error| crate::GuguError::DbFailed(format!("备份当前库文件失败: {error}")))?;
    }
    let staging = database.with_file_name(format!(".gugu-restore-{}.tmp", stamp(now())));
    std::fs::copy(source, &staging).map_err(|error| {
        crate::GuguError::DbFailed(format!("复制备份到 {} 失败: {error}", staging.display()))
    })?;
    std::fs::rename(&staging, &database).map_err(|error| {
        let _ = std::fs::remove_file(&staging);
        crate::GuguError::DbFailed(format!(
            "替换库文件失败（可能仍被其他进程占用，先停掉使用它的程序再试）: {error}"
        ))
    })?;
    Ok(format!(
        "已替换库文件；替换前的文件留作 {}",
        forward(&rollback)
    ))
}

// ── 共用 ─────────────────────────────────────────────────

/// 用本机导出工具执行一次；失败时正文带上工具原话。
fn run_tool(instance: &Instance, program: &str, args: &[String]) -> crate::Result<()> {
    let binary = super::client_of(instance, program)?;
    let password = password_of(instance)?;
    let envs = password_envs(instance.engine, password.as_deref());
    let exec = exec::exec_limited(&binary, args, JOB_TIMEOUT, None, &envs, JOB_OUTPUT)
        .map_err(crate::GuguError::DbFailed)?;
    if exec.succeeded() {
        return Ok(());
    }
    Err(crate::GuguError::DbFailed(format!(
        "{} 失败（退出码 {:?}）：{}",
        program, exec.code, exec.text
    )))
}

/// 口令走各客户端约定的环境变量，与查询控制台同一套。
fn password_envs(engine: Engine, password: Option<&str>) -> Vec<(&'static str, &str)> {
    let Some(password) = password else {
        return Vec::new();
    };
    let key = match engine {
        Engine::Mysql | Engine::MariaDb => "MYSQL_PWD",
        Engine::Postgres => "PGPASSWORD",
        Engine::Redis => "REDISCLI_AUTH",
        Engine::Sqlite => return Vec::new(),
    };
    vec![(key, password)]
}

/// 库名：备份与恢复都只针对实例登记的那个库。
fn database_of(instance: &Instance, action: &str) -> crate::Result<String> {
    instance.database.clone().ok_or_else(|| {
        crate::GuguError::BadRequest(format!(
            "实例「{}」没有登记 database，{action}无法确定目标库",
            instance.name
        ))
    })
}

fn forward(path: &Path) -> String {
    crate::config::path_to_forward_slashes(path)
}

fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

/// 文件名里的时间戳：定长、字典序等于时间序。
fn stamp(moment: chrono::DateTime<chrono::Utc>) -> String {
    moment.format("%Y%m%d-%H%M%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(engine: Engine, database: Option<&str>) -> Instance {
        Instance {
            name: "hub-sqlite".to_string(),
            engine,
            binary: None,
            config: None,
            datadir: None,
            port: None,
            socket: None,
            host: None,
            user: None,
            password_env: None,
            database: database.map(str::to_string),
            process: None,
            configured: true,
            problem: None,
        }
    }

    #[test]
    fn a_file_of_another_instance_is_not_mine() {
        let dir = crate::tests::support::tempdir();
        let other = dir.path().join("hub-mysql-20260101-000000.sql");
        std::fs::write(&other, "dump").expect("写文件");
        let item = instance(Engine::Sqlite, Some("/tmp/app.db"));
        assert!(!belongs_to(&item, &other));
        assert!(resolve(&item, dir.path(), "hub-mysql-20260101-000000.sql").is_err());
    }

    #[test]
    fn paths_out_of_the_backup_directory_are_refused() {
        let dir = crate::tests::support::tempdir();
        let item = instance(Engine::Sqlite, Some("/tmp/app.db"));
        let error = resolve(&item, dir.path(), "../hub-sqlite-x.db").expect_err("越界应被拒");
        assert!(
            matches!(error, crate::GuguError::DbPathDenied(_)),
            "{error}"
        );
        let error = resolve(&item, dir.path(), "sub/hub-sqlite-x.db").expect_err("带目录应被拒");
        assert!(
            matches!(error, crate::GuguError::DbPathDenied(_)),
            "{error}"
        );
    }

    #[test]
    fn the_oldest_backups_are_pruned_first() {
        let dir = crate::tests::support::tempdir();
        for moment in ["20260101-000000", "20260102-000000", "20260103-000000"] {
            std::fs::write(dir.path().join(format!("app-{moment}.db")), "x").expect("写备份");
        }
        std::fs::write(dir.path().join("other-20260104-000000.db"), "x").expect("写别的实例");
        let item = Instance {
            name: "app".to_string(),
            ..instance(Engine::Sqlite, Some("/tmp/app.db"))
        };
        let removed = prune(dir.path(), &item, 2).expect("裁剪");
        assert_eq!(removed, vec!["app-20260101-000000.db".to_string()]);
        assert!(dir.path().join("other-20260104-000000.db").is_file());
    }

    #[test]
    fn vacuum_statement_escapes_quotes() {
        assert_eq!(
            sqlite_vacuum_statement(Path::new("/tmp/a'b.db")),
            "VACUUM INTO '/tmp/a''b.db';"
        );
    }

    #[test]
    fn sqlite_header_is_read_without_loading_the_whole_file() {
        let dir = crate::tests::support::tempdir();
        let good = dir.path().join("good.db");
        std::fs::write(&good, b"SQLite format 3\0rest").expect("写库头");
        assert!(is_sqlite_database(&good).expect("读头"));
        let bad = dir.path().join("bad.db");
        std::fs::write(&bad, b"not a database").expect("写文件");
        assert!(!is_sqlite_database(&bad).expect("读头"));
    }

    /// 实例名可以带 `-`：`web` 的裁剪不能删掉 `web-2` 的备份。
    #[test]
    fn prune_does_not_claim_a_similarly_named_instance() {
        let dir = crate::tests::support::tempdir();
        let web = Instance {
            name: "web".to_string(),
            ..instance(Engine::Mysql, Some("app"))
        };
        let other = dir.path().join("web-2-20260101-000000.sql");
        std::fs::write(&other, "other").expect("写别的实例备份");
        assert!(
            !belongs_to(&web, &other),
            "时间戳前多出的 `2-` 说明不是本实例"
        );

        std::fs::write(dir.path().join("web-20260101-000000.sql"), "old").expect("写旧备份");
        std::fs::write(dir.path().join("web-20260102-000000.sql"), "new").expect("写新备份");
        let removed = prune(dir.path(), &web, 1).expect("裁剪");
        assert_eq!(removed, vec!["web-20260101-000000.sql".to_string()]);
        assert!(other.is_file(), "另一个实例的备份必须保留");
    }

    #[test]
    fn the_stamp_is_fixed_width_so_names_sort_by_time() {
        let earlier = stamp(
            chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
                .expect("解析时间")
                .with_timezone(&chrono::Utc),
        );
        let later = stamp(
            chrono::DateTime::parse_from_rfc3339("2026-11-28T13:00:00Z")
                .expect("解析时间")
                .with_timezone(&chrono::Utc),
        );
        assert_eq!(earlier, "20260102-030405");
        assert!(earlier < later);
    }

    #[test]
    fn each_engine_declares_its_own_extension() {
        assert_eq!(extension(Engine::Mysql), "sql");
        assert_eq!(extension(Engine::MariaDb), "sql");
        assert_eq!(extension(Engine::Postgres), "sql");
        assert_eq!(extension(Engine::Redis), "rdb");
        assert_eq!(extension(Engine::Sqlite), "db");
    }

    #[test]
    fn two_backups_in_the_same_second_get_distinct_names() {
        let dir = crate::tests::support::tempdir();
        let first = free_name(dir.path(), "app-20260101-000000", "db");
        std::fs::write(&first, "x").expect("写备份");
        let second = free_name(dir.path(), "app-20260101-000000", "db");
        assert_ne!(first, second);
        assert_eq!(
            second
                .file_name()
                .map(|name| name.to_string_lossy().to_string()),
            Some("app-20260101-000000-2.db".to_string())
        );
    }

    #[test]
    fn a_database_is_required_for_logical_dumps() {
        let item = instance(Engine::Mysql, None);
        let error = database_of(&item, "mysqldump").expect_err("缺库名应报错");
        assert!(error.to_string().contains("database"), "{error}");
    }
}
