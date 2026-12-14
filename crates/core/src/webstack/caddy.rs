//! Caddyfile 站点块解析。
//!
//! Caddy 的配置模型是「站点地址 + 块」：`example.com { root * /var/www }`。
//! 这里按行与花括号拆块，块内只认 `root`、`reverse_proxy`、`tls` 几类能落进
//! 统一站点模型的指令，其余原样跳过。语法是否合法交给 `caddy validate`。

use std::path::Path;

use crate::config::path_to_forward_slashes;

use super::{resolve_config_path, Parse, Site, SiteCert};

/// 解析 Caddyfile。
///
/// # Errors
/// 文件读不到或块结构没有收尾时返回原因（含行号）。
pub fn parse(path: &Path) -> Result<Parse, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let root = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    let mut sites = Vec::new();
    let mut warnings = Vec::new();
    let mut current: Option<Site> = None;
    let mut depth = 0usize;
    let mut pending: Option<(String, usize)> = None;
    let mut global = false;
    let mut opened_at = 0usize;

    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        for piece in split_braces(strip_comment(raw)) {
            if global {
                match piece.as_str() {
                    "{" => depth += 1,
                    "}" => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            global = false;
                        }
                    }
                    _ => {}
                }
                continue;
            }

            if depth == 0 {
                match piece.as_str() {
                    "{" => match pending.take() {
                        Some((address, line)) => {
                            // `(name) { ... }` 是可复用的片段，不是站点；整块跳过。
                            current = (!is_snippet(&address))
                                .then(|| site_from_address(&address, path, &root, line));
                            depth = 1;
                            opened_at = line;
                        }
                        None => {
                            // 顶层的裸 `{` 是全局选项块，整体跳过。
                            global = true;
                            depth = 1;
                        }
                    },
                    "}" => {
                        warnings.push(format!("{number}: 多出一个 `}}`"));
                    }
                    other => pending = Some((other.to_string(), number)),
                }
                continue;
            }

            match piece.as_str() {
                "{" => depth += 1,
                "}" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        if let Some(site) = current.take() {
                            sites.push(site);
                        }
                    }
                }
                other if depth == 1 => {
                    if let Some(site) = current.as_mut() {
                        apply_directive(site, other, &root);
                    }
                }
                _ => {}
            }
        }
    }

    if depth != 0 {
        warnings.push(format!(
            "第 {opened_at} 行开始的块没有收尾，文件在第 {} 行结束",
            text.lines().count()
        ));
    }
    if sites.is_empty() && warnings.is_empty() {
        warnings.push("Caddyfile 里没有找到站点块".to_string());
    }
    Ok(Parse { sites, warnings })
}

/// Caddyfile 片段定义：`(name) { ... }`。
fn is_snippet(address: &str) -> bool {
    let address = address.trim();
    address.starts_with('(') && address.ends_with(')')
}

/// 站点地址行：`example.com, www.example.com:8080` 或 `:8080`。
fn site_from_address(address: &str, config: &Path, root: &Path, line: usize) -> Site {
    let mut names = Vec::new();
    let mut listen = Vec::new();
    let mut ssl = false;
    for part in address.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (name, port, https) = split_address(part);
        if let Some(name) = name {
            names.push(name);
        }
        if let Some(port) = port {
            let port = port.to_string();
            if !listen.contains(&port) {
                listen.push(port);
            }
        }
        ssl |= https;
    }
    Site {
        names,
        listen,
        root: None,
        upstream: None,
        ssl,
        certs: Vec::new(),
        file: match config.strip_prefix(root) {
            Ok(relative) => path_to_forward_slashes(relative),
            Err(_) => path_to_forward_slashes(config),
        },
        line,
    }
}

/// 拆 `scheme://host:port`；没有端口时不给默认值，交给 Caddy 按 80/443 决定。
fn split_address(value: &str) -> (Option<String>, Option<u16>, bool) {
    let (rest, scheme_https) = if let Some(rest) = value.strip_prefix("https://") {
        (rest, Some(true))
    } else if let Some(rest) = value.strip_prefix("http://") {
        (rest, Some(false))
    } else {
        (value, None)
    };
    // 去掉路径部分：`example.com/api/*` 只关心主机。
    let rest = rest.split('/').next().unwrap_or(rest);
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || rest.starts_with('[') => {
            match port.parse::<u16>() {
                Ok(port) => (host, Some(port)),
                Err(_) => (rest, None),
            }
        }
        _ => (rest, None),
    };
    let name = host.trim().trim_matches(['[', ']']).trim();
    let https = scheme_https.unwrap_or(false);
    ((!name.is_empty()).then(|| name.to_string()), port, https)
}

/// 块内只取能落进统一模型的指令。
fn apply_directive(site: &mut Site, line: &str, root: &Path) {
    let words: Vec<&str> = line.split_whitespace().collect();
    let Some(name) = words.first().copied() else {
        return;
    };
    match name {
        "root" => {
            if site.root.is_none() {
                // `root [<matcher>] <path>`：取最后一个词。
                if let Some(path) = words.last() {
                    site.root = Some(path.trim_matches('"').to_string());
                }
            }
        }
        "reverse_proxy" => {
            if site.upstream.is_none() {
                if let Some(upstream) = words.last() {
                    site.upstream = Some(upstream.trim_matches('"').to_string());
                }
            }
        }
        "tls" => {
            site.ssl = true;
            if let Some(found) = tls_files(&words[1..], root) {
                site.certs.push(found);
            }
        }
        _ => {}
    }
}

/// `tls <cert> <key>` 是文件形式；`tls internal`、`tls <邮箱>` 与块形式由 Caddy 自行管理证书。
fn tls_files(args: &[&str], root: &Path) -> Option<SiteCert> {
    let first = args.first().copied()?;
    if first.starts_with('{') || first == "internal" || first.contains('@') || first.contains("{$")
    {
        return None;
    }
    let cert = resolve_config_path(first, root)?;
    let key = args
        .get(1)
        .and_then(|value| resolve_config_path(value, root));
    Some(SiteCert { cert, key })
}

/// 去掉行尾注释：`#` 只有在行首或前面是空白时才算注释（`#` 可以出现在路径里）。
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut previous_space = true;
    for (index, ch) in line.char_indices() {
        match quote {
            Some(current) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == current {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '`' || ch == '\'' {
                    quote = Some(ch);
                } else if ch == '#' && previous_space {
                    return &line[..index];
                }
                previous_space = ch.is_whitespace();
            }
        }
    }
    line
}

/// 按花括号拆成片段；引号内与 `{$ENV}` 占位符里的花括号不拆。
fn split_braces(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if let Some(current_quote) = quote {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == current_quote {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '`' | '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            '{' if chars.peek() == Some(&'$') => {
                current.push(ch);
                for next in chars.by_ref() {
                    current.push(next);
                    if next == '}' {
                        break;
                    }
                }
            }
            '{' | '}' => {
                let piece = current.trim().to_string();
                if !piece.is_empty() {
                    out.push(piece);
                }
                current.clear();
                out.push(ch.to_string());
            }
            _ => current.push(ch),
        }
    }
    let piece = current.trim().to_string();
    if !piece.is_empty() {
        out.push(piece);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gugu-caddy-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    fn parse_text(dir: &Path, text: &str) -> Parse {
        let path = dir.join("Caddyfile");
        std::fs::write(&path, text).expect("写 Caddyfile");
        parse(&path).expect("应能解析")
    }

    #[test]
    fn a_site_block_yields_names_root_and_upstream() {
        let dir = temp("basic");
        let parsed = parse_text(
            &dir,
            r#"
# 注释行
example.com, www.example.com:8080 {
    root * /var/www/html
    reverse_proxy localhost:3000
}
"#,
        );
        assert_eq!(parsed.sites.len(), 1);
        let site = &parsed.sites[0];
        assert_eq!(site.names, vec!["example.com", "www.example.com"]);
        assert_eq!(site.listen, vec!["8080"]);
        assert_eq!(site.root.as_deref(), Some("/var/www/html"));
        assert_eq!(site.upstream.as_deref(), Some("localhost:3000"));
        assert!(!site.ssl);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn global_options_are_skipped() {
        let dir = temp("global");
        let parsed = parse_text(
            &dir,
            r#"
{
    email admin@example.com
}

a.test {
    respond "ok"
}
"#,
        );
        assert_eq!(parsed.sites.len(), 1);
        assert_eq!(parsed.sites[0].names, vec!["a.test"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn https_and_tls_are_both_recognized() {
        let dir = temp("tls");
        let parsed = parse_text(
            &dir,
            "https://secure.test {\n    root * /srv\n}\n\nother.test {\n    tls internal\n}\n",
        );
        assert_eq!(parsed.sites.len(), 2);
        assert!(parsed.sites[0].ssl, "https:// 地址应视为启用 TLS");
        assert!(parsed.sites[1].ssl, "块内 tls 指令应视为启用 TLS");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_single_line_block_still_parses() {
        let dir = temp("single");
        let parsed = parse_text(&dir, "one.test { respond \"hi\" }\n");
        assert_eq!(parsed.sites.len(), 1);
        assert_eq!(parsed.sites[0].names, vec!["one.test"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn env_placeholders_are_not_treated_as_braces() {
        let dir = temp("env");
        let parsed = parse_text(&dir, "{$DOMAIN} {\n    root * /srv/{$SITE}\n}\n");
        assert_eq!(parsed.sites.len(), 1);
        assert_eq!(parsed.sites[0].names, vec!["{$DOMAIN}"]);
        assert_eq!(parsed.sites[0].root.as_deref(), Some("/srv/{$SITE}"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unclosed_block_is_a_warning() {
        let dir = temp("open");
        let parsed = parse_text(&dir, "a.test {\n    root * /srv\n");
        assert!(parsed.warnings.iter().any(|text| text.contains("没有收尾")));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `(name) { ... }` 是片段定义，不是站点地址。
    #[test]
    fn snippet_blocks_are_not_sites() {
        let dir = temp("snippet");
        let parsed = parse_text(
            &dir,
            "(common) {\n    header X-Test yes\n}\n\na.test {\n    root * /srv\n}\n",
        );
        assert_eq!(parsed.sites.len(), 1, "{:?}", parsed.sites);
        assert_eq!(parsed.sites[0].names, vec!["a.test"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn escaped_quotes_do_not_close_strings_early() {
        // 反斜杠引号不应结束字符串，因此花括号与 # 都仍在引号内。
        assert_eq!(split_braces(r#"x "a\"{b" d"#).len(), 1);
        assert_eq!(strip_comment(r##"x "a\"#b" # tail"##), r##"x "a\"#b" "##);
    }

    #[test]
    fn ports_are_read_from_each_address_form() {
        assert_eq!(split_address("example.com:8080").1, Some(8080));
        assert_eq!(split_address(":9000").1, Some(9000));
        assert_eq!(split_address("https://a.test").0.as_deref(), Some("a.test"));
        assert!(split_address("https://a.test").2);
        assert_eq!(split_address("a.test").1, None);
        assert_eq!(split_address("[::1]:7000").1, Some(7000));
    }
}
