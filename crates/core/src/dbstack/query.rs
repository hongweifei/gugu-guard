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

use super::{client_of, password_of, Engine, Instance};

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
    if count_statements(instance.engine, statement) > 1 {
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

/// 语句条数：分号在引号、字符串与注释里不算分隔，MySQL 的可执行注释 `/*! ... */` 按代码处理。
fn count_statements(engine: Engine, statement: &str) -> usize {
    let mut count = 0;
    let mut seen = false;
    scan_code(engine, statement, |ch| match ch {
        ';' => {
            if seen {
                count += 1;
                seen = false;
            }
        }
        other if !other.is_whitespace() => seen = true,
        _ => {}
    });
    if seen {
        count += 1;
    }
    count
}

/// SQL 里会被 `EXPLAIN ANALYZE`、数据修改 CTE 或 `SELECT ... INTO` 实际执行的写操作。
const WRITE_WORDS: &[&str] = &[
    "insert", "update", "delete", "merge", "replace", "create", "drop", "alter", "truncate",
    "grant", "revoke", "copy", "call", "do", "vacuum", "reindex", "refresh", "attach", "detach",
    "rename", "lock", "unlock", "set", "reset", "load", "import", "into", "outfile", "dumpfile",
];

/// SQLite 中带参数也仍然只读的 PRAGMA；其余带 `(...)` 的写法可能改设置（如 `journal_mode(WAL)`）。
const READ_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "table_list",
    "index_info",
    "index_list",
    "index_xinfo",
    "foreign_key_list",
    "foreign_key_check",
    "integrity_check",
    "quick_check",
    "database_list",
    "collation_list",
    "function_list",
    "module_list",
    "pragma_list",
    "compile_options",
];

/// 只读判定：首个关键字决定语句大类，整句（跳过字符串与注释）不得出现写操作。
///
/// 只看首个词不够：`WITH x AS (SELECT ...) DELETE ...`、`EXPLAIN ANALYZE DELETE ...`
/// 与 `SELECT ... INTO OUTFILE` 都是首词只读、实际写入。整句扫描同时也让 CTE 的
/// 写关键字不再受「前 32 个词」限制。
fn is_read_only(engine: Engine, statement: &str) -> bool {
    if engine == Engine::Redis {
        let head: Vec<String> = statement
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .collect();
        return redis_read_only(&head);
    }

    let words = all_words(engine, statement);
    let Some(first) = words.first().map(String::as_str) else {
        return false;
    };
    let writes = words
        .iter()
        .any(|word| WRITE_WORDS.contains(&word.as_str()));

    match engine {
        Engine::Mysql | Engine::MariaDb => {
            matches!(
                first,
                "select" | "show" | "describe" | "desc" | "explain" | "use" | "with"
            ) && !writes
        }
        Engine::Postgres => {
            matches!(
                first,
                "select" | "show" | "explain" | "table" | "values" | "with"
            ) && !writes
        }
        Engine::Sqlite => {
            if first == "pragma" {
                return pragma_is_read_only(engine, statement, &words);
            }
            matches!(first, "select" | "explain" | "table" | "values" | "with") && !writes
        }
        Engine::Redis => unreachable!("Redis 在函数开头已经处理"),
    }
}

/// `PRAGMA` 的只读判定：赋值（`=`）必写；带参数时只认已知的只读 pragma；
/// 裸写法里少数维护命令（如 `optimize`）也按写处理。
fn pragma_is_read_only(engine: Engine, statement: &str, words: &[String]) -> bool {
    let Some(name) = words.get(1).map(String::as_str) else {
        return false;
    };
    if contains_code_char(engine, statement, '=') {
        return false;
    }
    if contains_code_char(engine, statement, '(') {
        return READ_PRAGMAS.contains(&name);
    }
    !matches!(
        name,
        "optimize"
            | "wal_checkpoint"
            | "incremental_vacuum"
            | "shrink_memory"
            | "soft_heap_limit"
            | "hard_heap_limit"
    )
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

/// 整句里的词（小写），跳过字符串与注释；用于「任何位置出现写关键字」的判定。
fn all_words(engine: Engine, statement: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    scan_code(engine, statement, |ch| {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    });
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// 字符串与注释之外是否出现某个字符。
fn contains_code_char(engine: Engine, statement: &str, target: char) -> bool {
    let mut found = false;
    scan_code(engine, statement, |ch| {
        if ch == target {
            found = true;
        }
    });
    found
}

/// 按 SQL 词法扫描：字符串、引号标识符与注释内容不交给 `code`；
/// MySQL 的 `/*! ... */` 是会被执行的注释，其中内容继续按代码扫描。
fn scan_code(engine: Engine, text: &str, mut code: impl FnMut(char)) {
    let chars: Vec<char> = text.chars().collect();
    let mysql = matches!(engine, Engine::Mysql | Engine::MariaDb);
    let mut index = 0;
    let mut exec_comment = false;
    while index < chars.len() {
        let ch = chars[index];
        if exec_comment {
            if ch == '*' && chars.get(index + 1) == Some(&'/') {
                exec_comment = false;
                index += 2;
            } else {
                code(ch);
                index += 1;
            }
            continue;
        }

        if matches!(ch, '\'' | '"' | '`') {
            let quote = ch;
            index += 1;
            while index < chars.len() {
                let inner = chars[index];
                if mysql && inner == '\\' {
                    index = (index + 2).min(chars.len());
                    continue;
                }
                if inner == quote {
                    // SQL 用双写引号表示转义（'it''s'）。
                    if chars.get(index + 1) == Some(&quote) {
                        index += 2;
                        continue;
                    }
                    index += 1;
                    break;
                }
                index += 1;
            }
            continue;
        }

        if ch == '-' && chars.get(index + 1) == Some(&'-') {
            // MySQL 的 `--` 后面必须跟空白才算注释；否则是减号表达式。
            let comment = !mysql
                || chars
                    .get(index + 2)
                    .is_none_or(|next| next.is_whitespace() || next.is_control());
            if comment {
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                }
                continue;
            }
        }
        if mysql && ch == '#' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'*') {
            if mysql && chars.get(index + 2) == Some(&'!') {
                index += 3;
                exec_comment = true;
                continue;
            }
            index += 2;
            while index < chars.len() {
                if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    index += 2;
                    break;
                }
                index += 1;
            }
            continue;
        }

        code(ch);
        index += 1;
    }
}

/// 客户端命令：可执行文件、参数与口令环境变量。
type Command = (PathBuf, Vec<String>, Vec<(String, String)>);

/// 组装客户端命令。
fn command_of(instance: &Instance, statement: &str) -> crate::Result<Command> {
    let program = client_of(instance, instance.engine.client_program())?;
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

    /// 首词只读但实际会写的语句：EXPLAIN ANALYZE、SELECT INTO、可执行注释。
    #[test]
    fn read_only_rejects_actions_hidden_behind_read_keywords() {
        assert!(!is_read_only(
            Engine::Postgres,
            "EXPLAIN ANALYZE DELETE FROM t"
        ));
        assert!(is_read_only(Engine::Postgres, "EXPLAIN ANALYZE SELECT 1"));
        assert!(!is_read_only(
            Engine::Mysql,
            "SELECT * FROM t INTO OUTFILE '/tmp/x'"
        ));
        assert!(!is_read_only(
            Engine::Postgres,
            "SELECT * INTO new_table FROM t"
        ));
        assert!(!is_read_only(Engine::Mysql, "/*! DELETE FROM t */"));
        assert!(is_read_only(Engine::Mysql, "/* 注释 */ SELECT 1"));
        // 字符串里的写关键字只是值，不影响判定。
        assert!(is_read_only(Engine::Postgres, "SELECT 'delete' AS word"));
    }

    /// CTE 的写关键字不能靠「出现在前 32 个词之后」藏起来。
    #[test]
    fn cte_write_is_found_anywhere_in_the_statement() {
        let padding = (0..40)
            .map(|index| format!("col{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let statement = format!("WITH x AS (SELECT {padding}) DELETE FROM t");
        assert!(!is_read_only(Engine::Postgres, &statement), "{statement}");
    }

    /// SQLite 的 PRAGMA 带参数写法可以改设置，不能只看有没有 `=`。
    #[test]
    fn pragma_arguments_do_not_bypass_the_write_switch() {
        assert!(!is_read_only(Engine::Sqlite, "PRAGMA journal_mode(WAL)"));
        assert!(is_read_only(Engine::Sqlite, "PRAGMA table_info(t)"));
        assert!(is_read_only(Engine::Sqlite, "PRAGMA integrity_check"));
        assert!(!is_read_only(Engine::Sqlite, "PRAGMA optimize"));
    }

    #[test]
    fn semicolons_inside_quotes_do_not_split_statements() {
        assert_eq!(count_statements(Engine::Postgres, "select ';' as a"), 1);
        assert_eq!(count_statements(Engine::Postgres, "select 1; select 2"), 2);
        assert_eq!(count_statements(Engine::Postgres, "select 1;"), 1);
        // 注释里的分号不算语句分隔；MySQL 的可执行注释里则算。
        assert_eq!(count_statements(Engine::Postgres, "select 1 -- ;\n"), 1);
        assert_eq!(
            count_statements(Engine::Mysql, "select 1 /*! ; delete from t */"),
            2
        );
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
