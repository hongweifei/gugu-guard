//! 配置文法的词法层：三种数据库的配置文件都归约成「段 + 键值 + 行号」。
//!
//! - MySQL / MariaDB（`my.cnf`）：ini，支持 `[mysqld]` 段与 `#` `;` 两种注释；
//! - PostgreSQL（`postgresql.conf`）：`key = value`，`#` 注释；
//! - Redis（`redis.conf`）：`key value`，`#` 注释，值可含空格。
//!
//! 解析只服务于巡检：给出关键参数与可疑项，不承担语法权威。`include` 指令不展开，
//! 由调用方提示「被包含的文件未纳入检查」。

/// 一条键值。`line` 从 1 开始，便于面板直接指到行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
    pub line: usize,
}

/// ini 的一个段；段外的键收在 [`Ini::globals`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub line: usize,
    pub entries: Vec<Entry>,
}

/// ini 解析结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ini {
    pub globals: Vec<Entry>,
    pub sections: Vec<Section>,
}

impl Ini {
    /// 按段名取段；段名不计大小写，旁边的 `[mysqld]` 与 `[ mysqld ]` 等价。
    #[must_use]
    pub fn section(&self, name: &str) -> Option<&Section> {
        self.sections
            .iter()
            .find(|section| trim_ascii(&section.name).eq_ignore_ascii_case(name))
    }

    /// 取键：先在指定段里找，再退回段外；`section` 为 None 时只看段外。
    #[must_use]
    pub fn lookup(&self, section: Option<&str>, key: &str) -> Option<&Entry> {
        if let Some(name) = section {
            if let Some(found) = self.section(name) {
                if let Some(entry) = found.entries.iter().find(|entry| key_eq(&entry.key, key)) {
                    return Some(entry);
                }
            }
        }
        self.globals.iter().find(|entry| key_eq(&entry.key, key))
    }

    /// 段与段外的全部键值，保持文件里的先后顺序。
    #[must_use]
    pub fn entries(&self) -> Vec<(&Entry, Option<&str>)> {
        let mut out: Vec<(&Entry, Option<&str>)> = Vec::new();
        for entry in &self.globals {
            out.push((entry, None));
        }
        for section in &self.sections {
            for entry in &section.entries {
                out.push((entry, Some(section.name.as_str())));
            }
        }
        out
    }
}

/// 键名比较：忽略大小写，把 `-` 与 `_` 视为同一个字符（MySQL 两种写法都认）。
#[must_use]
pub fn key_eq(left: &str, right: &str) -> bool {
    let a = normalize_key(left);
    let b = normalize_key(right);
    a == b
}

/// 解析带单位的容量：`128`、`128K`、`128MB`、`1G`、`8kB` 都按字节返回。
///
/// 三种配置文法都用这一套：MySQL 与 Redis 认 `K/M/G`，PostgreSQL 写 `kB/MB/GB`。
#[must_use]
pub fn parse_size(text: &str) -> Option<u64> {
    let trimmed = trim_ascii(text);
    let digits_end = trimmed
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (digits, rest) = trimmed.split_at(digits_end);
    let value: u64 = digits.parse().ok()?;
    let multiplier = match rest.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1024,
        "m" | "mb" => 1024 * 1024,
        "g" | "gb" => 1024 * 1024 * 1024,
        "t" | "tb" => 1024_u64.pow(4),
        _ => return None,
    };
    value.checked_mul(multiplier)
}

fn normalize_key(key: &str) -> String {
    trim_ascii(key)
        .chars()
        .map(|ch| match ch {
            '-' => '_',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// 解析 ini；`comment` 是本格式的注释起始字符。
#[must_use]
pub fn parse_ini(text: &str, comment: &[char]) -> Ini {
    let mut ini = Ini::default();
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (index, raw) in body.lines().enumerate() {
        let line_no = index + 1;
        let code = strip_comment(raw, comment);
        let line = trim_ascii(code);
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            ini.sections.push(Section {
                name: trim_ascii(name).to_string(),
                line: line_no,
                entries: Vec::new(),
            });
            continue;
        }
        let Some(entry) = parse_entry(line, line_no, true) else {
            continue;
        };
        match ini.sections.last_mut() {
            Some(section) => section.entries.push(entry),
            None => ini.globals.push(entry),
        }
    }
    ini
}

/// 解析「键 值」型配置；`=` 与空白都当分隔符，`key = value` 与 `key value` 通用。
#[must_use]
pub fn parse_pairs(text: &str, comment: &[char]) -> Vec<Entry> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Vec::new();
    for (index, raw) in body.lines().enumerate() {
        let line_no = index + 1;
        let code = strip_comment(raw, comment);
        let line = trim_ascii(code);
        if line.is_empty() {
            continue;
        }
        if let Some(entry) = parse_entry(line, line_no, false) {
            out.push(entry);
        }
    }
    out
}

/// 一行键值：优先按 `=` 切，没有 `=` 再按第一段空白切。
fn parse_entry(line: &str, line_no: usize, allow_empty: bool) -> Option<Entry> {
    let (key, value) = match line.split_once('=') {
        Some((key, value)) => (key, value),
        None => match line.split_once(char::is_whitespace) {
            Some((key, value)) => (key, value),
            None => (line, ""),
        },
    };
    let key = trim_ascii(key);
    if key.is_empty() {
        return None;
    }
    let value = unquote(trim_ascii(value));
    if value.is_empty() && !allow_empty && !line.contains(char::is_whitespace) {
        // `key value` 型里只有键名的一行没有意义（PostgreSQL 的布尔开关写作 `key = on`）。
        return None;
    }
    Some(Entry {
        key: key.to_string(),
        value,
        line: line_no,
    })
}

/// 截掉注释：引号内的注释字符是值的一部分。
fn strip_comment<'a>(line: &'a str, comment: &[char]) -> &'a str {
    let mut quote: Option<char> = None;
    for (offset, ch) in line.char_indices() {
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if comment.contains(&ch) {
            return &line[..offset];
        }
    }
    line
}

/// 去掉成对的首尾引号。
fn unquote(value: &str) -> String {
    let trimmed = trim_ascii(value);
    for quote in ['"', '\''] {
        if trimmed.len() >= 2 && trimmed.starts_with(quote) && trimmed.ends_with(quote) {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    trimmed.to_string()
}

/// 只去首尾空白，不动内部；值里的空格是值的一部分（Redis `save 900 1`）。
fn trim_ascii(value: &str) -> &str {
    value.trim_matches(|ch: char| ch.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_keeps_sections_and_line_numbers() {
        let text = "# 顶部注释\n[mysqld]\nport = 3306\nskip-name-resolve\n\n[client]\nsocket=/tmp/mysql.sock\n";
        let ini = parse_ini(text, &['#', ';']);
        assert_eq!(ini.globals.len(), 0);
        assert_eq!(ini.sections.len(), 2);
        let mysqld = ini.section("MYSQLD").expect("段名不计大小写");
        assert_eq!(mysqld.line, 2);
        assert_eq!(mysqld.entries[0].line, 3);
        assert_eq!(mysqld.entries[0].value, "3306");
        assert_eq!(mysqld.entries[1].key, "skip-name-resolve");
        assert_eq!(mysqld.entries[1].value, "");
        assert_eq!(
            ini.lookup(Some("client"), "socket")
                .map(|e| e.value.as_str()),
            Some("/tmp/mysql.sock")
        );
    }

    #[test]
    fn a_lookup_falls_back_to_the_global_scope() {
        let ini = parse_ini("datadir=/var/lib/mysql\n[mysqld]\nport=3307\n", &['#']);
        assert_eq!(
            ini.lookup(Some("mysqld"), "datadir")
                .map(|e| e.value.as_str()),
            Some("/var/lib/mysql")
        );
        assert_eq!(
            ini.lookup(Some("mysqld"), "PORT").map(|e| e.value.as_str()),
            Some("3307")
        );
    }

    #[test]
    fn quotes_protect_comment_characters() {
        let text = "requirepass \"a#b;c\"\n# 注释\n";
        let pairs = parse_pairs(text, &['#']);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].value, "a#b;c");
    }

    #[test]
    fn both_separator_styles_are_understood() {
        let pairs = parse_pairs("# 注释\nshared_buffers = 128MB\nmaxmemory 256mb\n", &['#']);
        assert_eq!(pairs[0].key, "shared_buffers");
        assert_eq!(pairs[0].value, "128MB");
        assert_eq!(pairs[0].line, 2);
        assert_eq!(pairs[1].key, "maxmemory");
        assert_eq!(pairs[1].value, "256mb");
    }

    #[test]
    fn key_comparison_treats_dash_and_underscore_alike() {
        assert!(key_eq("bind-address", "BIND_ADDRESS"));
        assert!(key_eq(" pid-file ", "pid_file"));
        assert!(!key_eq("port", "ports"));
    }

    #[test]
    fn single_quotes_and_escapes_are_left_alone() {
        let pairs = parse_pairs("log_line_prefix = '%m [%p] '\n", &['#']);
        assert_eq!(pairs[0].value, "%m [%p] ");
    }

    #[test]
    fn sizes_accept_every_unit_spelling() {
        assert_eq!(parse_size("128"), Some(128));
        assert_eq!(parse_size("128K"), Some(128 * 1024));
        assert_eq!(parse_size("128MB"), Some(128 * 1024 * 1024));
        assert_eq!(parse_size("1g"), Some(1024 * 1024 * 1024));
        assert_eq!(parse_size("8kB"), Some(8 * 1024));
        assert_eq!(parse_size("128XB"), None);
        assert_eq!(parse_size("abc"), None);
    }
}
