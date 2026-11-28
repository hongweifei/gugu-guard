//! 查询控制台：在本机客户端上执行一条语句，拿回表格或文本结果。
//!
//! 只读语句默认放行：`SELECT` / `SHOW` / `EXPLAIN` / `PRAGMA` 读取类，以及 Redis 的
//! 读命令。写语句要 `daemon.dbstack.write` 打开，判定按首个关键字，未知关键字一律
//! 当作写语句处理——宁可多一次拒绝，也不让面板绕过写开关。
//!
//! 执行只调用本机客户端（`mysql` / `psql` / `redis-cli` / `sqlite3`），不引入数据库驱动：
//! 守护进程不需要管理连接池，也不必为四种协议各背一份依赖。口令经环境变量传入
//! （`MYSQL_PWD` / `PGPASSWORD` / `REDISCLI_AUTH`），不写进命令行、不进日志。

use std::path::PathBuf;
use std::time::Duration;

use crate::exec;

use super::{Engine, Instance};

/// 单次查询的时限：控制台是临时查看，不承担长报表。
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
/// 结果集默认行数与上限。
const DEFAULT_LIMIT: usize = 200;
const MAX_LIMIT: usize = 1000;
/// 客户端输出上限：1000 行 × 每行几百字节足够，超出说明没有按行数裁剪。
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
/// 客户端连接的建连超时。
const CONNECT_TIMEOUT_SECS: u32 = 5;

/// 一次查询请求。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct QueryRequest {
    /// 一条语句；多条用分号会被拒绝，避免控制台变成脚本入口。
    pub statement: String,
    /// 返回行数上限，缺省 [`DEFAULT_LIMIT`]。
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 查询结果：表格结果给 `columns` 与 `rows`，文本结果（Redis）给 `output`。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QueryResult {
    pub engine: String,
    pub statement: String,
    /// 客户端正常退出；为 false 时 `output` 是它的错误原文。
    pub ok: bool,
    /// 语句是否按只读处理。
    pub read_only: bool,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// 行数或字节数超出上限时为 true。
    pub truncated: bool,
    pub elapsed_ms: u64,
    /// 客户端原话：出错时是错误信息，Redis 的结果也在这里。
    pub output: String,
}

pub(super) fn run(
    instance: &Instance,
    request: &QueryRequest,
    writable: bool,
) -> crate::Result<QueryResult> {
    let statement = request.statement.trim().trim_end_matches(';').trim();
    if statement.is_empty() {
        return Err(crate::GuguError::BadRequest("语句为空".to_string()));
    }
    if count_statements(statement) > 1 {
        return Err(crate::GuguError::BadRequest(
            "一次只能执行一条语句；分号分隔的多条语句请在客户端里执行".to_string(),
        ));
    }
    let read_only = is_read_only(instance.engine, statement);
    if !read_only && !writable {
        return Err(crate::GuguError::DbReadOnly);
    }

    let limit = request.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let (program, args, envs) = command_of(instance, statement)?;
    let env_refs: Vec<(&str, &str)> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let exec = exec::exec_limited(&program, &args, QUERY_TIMEOUT, None, &env_refs, MAX_OUTPUT)
        .map_err(crate::GuguError::DbFailed)?;

    if !exec.succeeded() {
        return Ok(failed(
            instance,
            statement,
            read_only,
            exec.elapsed_ms,
            &exec.text,
        ));
    }

    let clipped = exec.text.contains("…（输出过长，已截断）");
    let mut result = match instance.engine {
        // Redis 的回复是文本，没有列可排。
        Engine::Redis => QueryResult {
            engine: instance.engine.as_str().to_string(),
            statement: statement.to_string(),
            ok: true,
            read_only,
            columns: Vec::new(),
            rows: Vec::new(),
            truncated: false,
            elapsed_ms: exec.elapsed_ms,
            output: String::new(),
        },
        _ => parse_table(instance.engine, &exec.text),
    };
    result.statement = statement.to_string();
    result.read_only = read_only;
    result.elapsed_ms = exec.elapsed_ms;
    result.output = exec.text;
    result.truncated |= clipped;
    if result.rows.len() > limit {
        result.rows.truncate(limit);
        result.truncated = true;
    }
    Ok(result)
}

/// 执行失败：保留工具原话，同时把结果结构补齐，前端统一渲染。
fn failed(
    instance: &Instance,
    statement: &str,
    read_only: bool,
    elapsed_ms: u64,
    text: &str,
) -> QueryResult {
    QueryResult {
        engine: instance.engine.as_str().to_string(),
        statement: statement.to_string(),
        ok: false,
        read_only,
        columns: Vec::new(),
        rows: Vec::new(),
        truncated: false,
        elapsed_ms,
        output: text.to_string(),
    }
}

/// 语句条数：分号在引号里是值的一部分，不算分隔。
fn count_statements(statement: &str) -> usize {
    let mut count = 0;
    let mut seen = false;
    let mut quote: Option<char> = None;
    for ch in statement.chars() {
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            seen = true;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                quote = Some(ch);
                seen = true;
            }
            ';' => {
                if seen {
                    count += 1;
                    seen = false;
                }
            }
            _ if !ch.is_whitespace() => seen = true,
            _ => {}
        }
    }
    if seen {
        count += 1;
    }
    count
}

/// 只读判定：按首个关键字。未知关键字按写语句处理，写开关因此无法被绕过。
fn is_read_only(engine: Engine, statement: &str) -> bool {
    let head = head_words(statement);
    let first = match head.first() {
        Some(word) => word.as_str(),
        None => return false,
    };
    match engine {
        Engine::Mysql | Engine::MariaDb => {
            matches!(
                first,
                "select" | "show" | "describe" | "desc" | "explain" | "use"
            ) || with_is_read_only(&head)
        }
        Engine::Postgres => {
            matches!(first, "select" | "show" | "explain" | "table" | "values")
                || with_is_read_only(&head)
        }
        Engine::Sqlite => {
            // `PRAGMA name` 是读取；`PRAGMA name = value` 会改设置。
            matches!(first, "select" | "explain" | "table" | "values")
                || (first == "pragma" && !statement.contains('='))
                || with_is_read_only(&head)
        }
        Engine::Redis => redis_read_only(&head),
    }
}

/// Redis 的子命令决定只读与否：`CONFIG GET` 读，`CONFIG SET` 写。
fn redis_read_only(head: &[String]) -> bool {
    let sub = head.get(1).map(String::as_str);
    match head.first().map(String::as_str) {
        Some("config") => matches!(sub, Some("get" | "help")),
        Some("client") => matches!(
            sub,
            Some("list" | "info" | "getname" | "id" | "no-evict" | "no-touch")
        ),
        Some("slowlog") => matches!(sub, Some("get" | "len" | "help")),
        Some("memory") => matches!(sub, Some("usage" | "stats" | "doctor" | "malloc-stats")),
        Some(
            "command" | "info" | "ping" | "keys" | "scan" | "get" | "mget" | "strlen" | "type"
            | "ttl" | "pttl" | "exists" | "dbsize" | "hget" | "hgetall" | "hkeys" | "hvals"
            | "hexists" | "hlen" | "lrange" | "llen" | "smembers" | "scard" | "sismember"
            | "zrange" | "zcard" | "zscore" | "lastsave",
        ) => true,
        _ => false,
    }
}

/// `WITH` 开头的语句要看到写关键字才判写；递归 CTE 与普通 CTE 都是只读。
fn with_is_read_only(head: &[String]) -> bool {
    head.first().is_some_and(|word| word == "with")
        && !head
            .iter()
            .any(|word| matches!(word.as_str(), "insert" | "update" | "delete" | "merge"))
}

/// 首个词与紧随其后的词，用于 `WITH` 判定；注释与括号都跳过。
fn head_words(statement: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = statement.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch.to_ascii_lowercase());
            continue;
        }
        if !current.is_empty() {
            words.push(std::mem::take(&mut current));
            if words.len() >= 32 {
                break;
            }
        }
        // 行注释与块注释里的关键字不参与判定。
        if ch == '-' && chars.peek() == Some(&'-') {
            for next in chars.by_ref() {
                if next == '\n' {
                    break;
                }
            }
        } else if ch == '/' && chars.peek() == Some(&'*') {
            let mut prev = '\0';
            for next in chars.by_ref() {
                if prev == '*' && next == '/' {
                    break;
                }
                prev = next;
            }
        }
    }
    if !current.is_empty() && words.len() < 32 {
        words.push(current);
    }
    words
}

/// 客户端命令：可执行文件、参数与口令环境变量。
type Command = (PathBuf, Vec<String>, Vec<(String, String)>);

/// 组装客户端命令。
fn command_of(instance: &Instance, statement: &str) -> crate::Result<Command> {
    let program = client_program(instance)?;
    let mut args = Vec::new();
    let mut envs = Vec::new();
    let password = password_of(instance)?;
    let host = instance.host.as_deref().unwrap_or("127.0.0.1");
    let port = instance.port.or_else(|| instance.engine.default_port());

    match instance.engine {
        Engine::Mysql | Engine::MariaDb => {
            args.push(format!("--host={host}"));
            if let Some(port) = port {
                args.push(format!("--port={port}"));
            }
            if let Some(user) = &instance.user {
                args.push(format!("--user={user}"));
            }
            if let Some(database) = &instance.database {
                args.push(format!("--database={database}"));
            }
            args.push(format!("--connect-timeout={CONNECT_TIMEOUT_SECS}"));
            // batch 模式把 tab 与换行转义成 \t \n，表格解析因此不会被值里的制表符打乱。
            args.push("--batch".to_string());
            args.push(format!("--execute={statement}"));
            if let Some(password) = password {
                envs.push(("MYSQL_PWD".to_string(), password));
            }
        }
        Engine::Postgres => {
            args.push("-h".to_string());
            args.push(host.to_string());
            if let Some(port) = port {
                args.push("-p".to_string());
                args.push(port.to_string());
            }
            if let Some(user) = &instance.user {
                args.push("-U".to_string());
                args.push(user.clone());
            }
            if let Some(database) = &instance.database {
                args.push("-d".to_string());
                args.push(database.clone());
            }
            args.push("--no-psqlrc".to_string());
            args.push("--no-align".to_string());
            args.push("--field-separator=\t".to_string());
            args.push("--pset=footer=off".to_string());
            args.push("--set=ON_ERROR_STOP=1".to_string());
            args.push("-c".to_string());
            args.push(statement.to_string());
            if let Some(password) = password {
                envs.push(("PGPASSWORD".to_string(), password));
            }
        }
        Engine::Sqlite => {
            let path = super::sqlite::database_path(instance)
                .map_err(crate::error::GuguError::DbFailed)?;
            args.push("-header".to_string());
            args.push("-separator".to_string());
            args.push("\t".to_string());
            args.push(path.to_string_lossy().to_string());
            args.push(statement.to_string());
        }
        Engine::Redis => {
            args.push("-h".to_string());
            args.push(host.to_string());
            if let Some(port) = port {
                args.push("-p".to_string());
                args.push(port.to_string());
            }
            if let Some(path) = &instance.socket {
                args.push("-s".to_string());
                args.push(path.clone());
            }
            args.push("--no-auth-warning".to_string());
            // 语句就是一条 Redis 命令，按空白切分参数，不经 shell。
            for token in statement.split_whitespace() {
                args.push(token.to_string());
            }
            if let Some(password) = password {
                envs.push(("REDISCLI_AUTH".to_string(), password));
            }
        }
    }
    Ok((program, args, envs))
}

/// 客户端可执行文件：实例登记的 binary 优先，其次在 PATH 里找。
fn client_program(instance: &Instance) -> crate::Result<PathBuf> {
    if let Some(binary) = &instance.binary {
        let name = binary
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let client = instance.engine.client_program();
        if name == client || name.starts_with(&format!("{client}-")) {
            return Ok(binary.clone());
        }
    }
    exec::find_in_path(instance.engine.client_program()).ok_or_else(|| {
        crate::GuguError::DbUnavailable(format!(
            "本机没有 {} 客户端：装好 {}，或把它的路径写进实例「{}」的 binary",
            instance.engine.client_program(),
            instance.engine.client_program(),
            instance.name
        ))
    })
}

/// 口令来自实例指定的环境变量；变量未设置时按无口令连接处理。
fn password_of(instance: &Instance) -> crate::Result<Option<String>> {
    let Some(name) = instance.password_env.as_deref() else {
        return Ok(None);
    };
    let value = std::env::var(name).map_err(|_| {
        crate::GuguError::DbUnavailable(format!(
            "实例「{}」的 password_env 指向环境变量 {name}，但该变量没有值",
            instance.name
        ))
    })?;
    if value.is_empty() {
        return Err(crate::GuguError::DbUnavailable(format!(
            "环境变量 {name} 是空的"
        )));
    }
    Ok(Some(value))
}

/// 解析客户端输出的表格：首行是列名，其余是数据行。
fn parse_table(engine: Engine, text: &str) -> QueryResult {
    let mut lines = text.lines().filter(|line| !line.is_empty());
    let header = lines.next().unwrap_or_default();
    // 没有结果集的语句只会回一行命令标签（`CREATE TABLE`、`INSERT 0 1`）：整行大写，按无表格处理。
    let tag = !header.contains('\t')
        && text.lines().count() == 1
        && header
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == ' ');
    let columns: Vec<String> = if header.is_empty() || tag {
        Vec::new()
    } else {
        header.split('\t').map(ToString::to_string).collect()
    };
    let mut rows = Vec::new();
    if !columns.is_empty() {
        for line in lines {
            // psql 的脚注已用 footer=off 关掉；这里再挡一次 `(N rows)`。
            if line.starts_with('(') && line.ends_with(" rows)") {
                continue;
            }
            rows.push(
                line.split('\t')
                    .map(|item| unescape(item, engine))
                    .collect::<Vec<_>>(),
            );
        }
    }
    QueryResult {
        engine: engine.as_str().to_string(),
        statement: String::new(),
        ok: true,
        read_only: true,
        columns,
        rows,
        truncated: false,
        elapsed_ms: 0,
        output: text.to_string(),
    }
}

/// MySQL batch 模式把制表符、换行与反斜杠转义成字面量；其余客户端原样输出。
fn unescape(value: &str, engine: Engine) -> String {
    if !matches!(engine, Engine::Mysql | Engine::MariaDb) {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('0') => out.push('\0'),
            // 转义的反斜杠与末尾孤立的反斜杠都还原成一个反斜杠。
            Some('\\') | None => out.push('\\'),
            Some(other) => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个已登记端点的实例；测试只关心拼出来的命令。
    /// `binary` 指向与客户端同名的路径，拼装命令时不再依赖本机是否装了客户端。
    fn instance(engine: Engine) -> Instance {
        Instance {
            name: "probe".to_string(),
            engine,
            binary: Some(PathBuf::from(format!(
                "C:/gugu-test/{}.exe",
                engine.client_program()
            ))),
            config: None,
            datadir: None,
            port: Some(3306),
            socket: None,
            host: Some("10.0.0.5".to_string()),
            user: Some("gugu".to_string()),
            password_env: None,
            database: Some("app".to_string()),
            process: None,
            configured: true,
            problem: None,
        }
    }

    #[test]
    fn mysql_gets_batch_tsv_options_and_no_password_on_the_command_line() {
        let (_, args, envs) = command_of(&instance(Engine::Mysql), "SELECT 1").expect("拼装命令");
        assert!(args.contains(&"--batch".to_string()), "{args:?}");
        assert!(args.contains(&"--host=10.0.0.5".to_string()), "{args:?}");
        assert!(args.contains(&"--port=3306".to_string()), "{args:?}");
        assert!(args.contains(&"--database=app".to_string()), "{args:?}");
        assert!(args.contains(&"--execute=SELECT 1".to_string()), "{args:?}");
        // 口令只经环境变量传入，命令行里不留痕迹。
        assert!(
            !args.iter().any(|arg| arg.contains("--password")),
            "{args:?}"
        );
        assert!(envs.is_empty(), "没有登记 password_env 就不带口令");
    }

    #[test]
    fn postgres_asks_for_unaligned_tab_separated_output() {
        let (_, args, _) = command_of(&instance(Engine::Postgres), "SELECT 1").expect("拼装命令");
        assert!(args.contains(&"--no-align".to_string()), "{args:?}");
        assert!(
            args.contains(&"--field-separator=\t".to_string()),
            "{args:?}"
        );
        assert!(
            args.contains(&"--set=ON_ERROR_STOP=1".to_string()),
            "{args:?}"
        );
        assert!(args.contains(&"-d".to_string()), "{args:?}");
    }

    #[test]
    fn redis_commands_are_split_without_a_shell() {
        let (_, args, _) =
            command_of(&instance(Engine::Redis), "CONFIG GET maxmemory").expect("拼装命令");
        assert!(args.contains(&"CONFIG".to_string()), "{args:?}");
        assert!(args.contains(&"maxmemory".to_string()), "{args:?}");
        // 每个词单独一个参数，命令里没有引号与管道可乘之机。
        assert!(!args.iter().any(|arg| arg.contains(' ')), "{args:?}");
    }

    #[test]
    fn read_statements_are_recognised_per_engine() {
        assert!(is_read_only(Engine::Mysql, "SELECT 1"));
        assert!(is_read_only(Engine::Mysql, "  show tables"));
        assert!(is_read_only(Engine::Postgres, "EXPLAIN SELECT 1"));
        assert!(is_read_only(Engine::Sqlite, "PRAGMA integrity_check"));
        assert!(is_read_only(Engine::Redis, "INFO memory"));
        assert!(is_read_only(Engine::Redis, "config get maxmemory"));
    }

    #[test]
    fn write_statements_and_unknown_keywords_need_the_switch() {
        assert!(!is_read_only(Engine::Mysql, "DELETE FROM t"));
        assert!(!is_read_only(Engine::Mysql, "drop table t"));
        assert!(!is_read_only(Engine::Postgres, "VACUUM"));
        assert!(!is_read_only(Engine::Sqlite, "PRAGMA journal_mode = WAL"));
        assert!(!is_read_only(Engine::Redis, "FLUSHALL"));
        // 未知关键字按写语句处理，写开关无法被绕开。
        assert!(!is_read_only(Engine::Mysql, "do something"));
    }

    #[test]
    fn a_cte_counts_as_read_only_unless_it_writes() {
        assert!(is_read_only(
            Engine::Postgres,
            "WITH x AS (SELECT 1) SELECT * FROM x"
        ));
        assert!(!is_read_only(
            Engine::Postgres,
            "WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x"
        ));
    }

    #[test]
    fn semicolons_inside_quotes_do_not_split_statements() {
        assert_eq!(count_statements("select ';' as a"), 1);
        assert_eq!(count_statements("select 1; select 2"), 2);
        assert_eq!(count_statements("select 1;"), 1);
    }

    #[test]
    fn mysql_batch_escapes_are_undone() {
        assert_eq!(unescape("a\\tb", Engine::Mysql), "a\tb");
        assert_eq!(unescape("a\\nb", Engine::Mysql), "a\nb");
        assert_eq!(unescape("a\\tb", Engine::Postgres), "a\\tb");
    }

    #[test]
    fn a_tsv_block_becomes_columns_and_rows() {
        let result = parse_table(Engine::Postgres, "id\tname\n1\talpha\n2\tbeta");
        assert_eq!(result.columns, vec!["id", "name"]);
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.rows[1], vec!["2", "beta"]);
    }

    #[test]
    fn psql_command_tags_leave_no_rows() {
        let result = parse_table(Engine::Postgres, "CREATE TABLE");
        assert!(result.columns.is_empty());
        assert!(result.rows.is_empty());
    }

    #[test]
    fn a_single_row_result_keeps_its_header() {
        let result = parse_table(Engine::Postgres, "?column?\n1");
        assert_eq!(result.columns, vec!["?column?"]);
        assert_eq!(result.rows[0], vec!["1"]);
    }
}
