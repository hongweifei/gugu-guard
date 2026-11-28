//! 配置预览的脱敏：口令类键的值一律替换成 `******`。
//!
//! 面板要看清配置，但不能把 `requirepass`、`[client] password` 这类口令送到浏览器。
//! 脱敏保留行结构与键名，只替换值，因此对照行号仍然成立。

use super::Engine;

/// 键名归一化后命中这些词即视为口令：比较时忽略大小写与 `-`/`_` 差异。
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "requirepass",
    "masterauth",
    "secret",
    "auth_token",
    "authtoken",
];

/// 遮盖文本里的口令值；返回是否发生过遮盖。
#[must_use]
pub fn mask(text: &str, _engine: Engine) -> (String, bool) {
    let mut changed = false;
    let mut out = String::with_capacity(text.len());
    for (index, raw) in text.lines().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match mask_line(raw) {
            Some(replaced) => {
                changed = true;
                out.push_str(&replaced);
            }
            None => out.push_str(raw),
        }
    }
    if text.ends_with('\n') {
        out.push('\n');
    }
    (out, changed)
}

/// 单行脱敏：`key = value` 与 `key value` 都按第一个分隔符切。
fn mask_line(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
        return None;
    }
    let leading = line.len() - trimmed.len();
    let (key, value) = match trimmed.split_once('=') {
        Some((key, value)) => (key.trim(), value),
        None => {
            let (key, value) = trimmed.split_once(char::is_whitespace)?;
            (key.trim(), value)
        }
    };
    // 没有值的键（`requirepass` 裸写、`password =` 空赋值）不在这一层遮盖：
    // 口令为空本身不构成泄漏，巡检结论由各引擎的检查规则给出。
    if !is_secret(key) || value.trim().is_empty() {
        return None;
    }
    let separator = if trimmed.contains('=') { " = " } else { " " };
    Some(format!("{}{}{}******", &line[..leading], key, separator))
}

fn is_secret(key: &str) -> bool {
    let normalized: String = key
        .trim()
        .chars()
        .map(|ch| match ch {
            '-' => '_',
            other => other.to_ascii_lowercase(),
        })
        .collect();
    SECRET_KEYS.contains(&normalized.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_replaced_and_other_values_survive() {
        let text = "[client]\nuser = root\npassword = hunter2\nport=3306\n";
        let (masked, changed) = mask(text, Engine::Mysql);
        assert!(changed);
        assert!(masked.contains("password = ******"), "{masked}");
        assert!(!masked.contains("hunter2"));
        assert!(masked.contains("user = root"));
        assert!(masked.contains("port=3306"));
    }

    #[test]
    fn redis_directives_are_masked_in_place() {
        let text = "# requirepass 注释行不动\nrequirepass s3cret\nmaxmemory 256mb\n";
        let (masked, changed) = mask(text, Engine::Redis);
        assert!(changed);
        assert!(masked.contains("requirepass ******"), "{masked}");
        assert!(masked.contains("# requirepass 注释行不动"));
        assert!(masked.contains("maxmemory 256mb"));
    }

    #[test]
    fn a_value_less_key_has_nothing_to_hide() {
        let text = "requirepass\npassword =\n";
        let (masked, changed) = mask(text, Engine::Redis);
        assert!(!changed);
        assert_eq!(masked, text);
    }

    #[test]
    fn unrelated_keys_are_not_touched() {
        let text = "key_buffer_size = 8M\npid-file=/run/mysqld.pid\n";
        let (masked, changed) = mask(text, Engine::Mysql);
        assert!(!changed);
        assert_eq!(masked, text);
    }
}
