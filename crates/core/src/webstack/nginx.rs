//! nginx 指令树解析：按字符扫描配置文本，`include` 就地展开，保留来源文件与行号。
//!
//! 目标不是完整的 nginx 语法校验（那是 `nginx -t` 的事），而是把站点结构看清楚：
//! 哪个 `server` 监听什么、回哪个域名、静态根在哪、代理到哪。因此解析器只处理
//! 词法层面的花括号、分号与引号，遇到不认识的指令照样往下走。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::config::path_to_forward_slashes;

use super::{resolve_config_path, Parse, Site, SiteCert};

/// 一次展开允许读入的文件数上限，防止通配符把整盘扫一遍。
const MAX_FILES: usize = 512;
/// 展开后累计读入的字节上限。
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// include 的嵌套深度上限。
const MAX_DEPTH: usize = 8;

/// 一条指令：名字、参数、可选的块，以及它在哪个文件的哪一行。
#[derive(Debug, Clone)]
pub struct Directive {
    pub name: String,
    pub args: Vec<String>,
    pub block: Option<Vec<Directive>>,
    pub file: PathBuf,
    pub line: usize,
}

/// 解析主配置并抽出站点。
///
/// # Errors
/// 主配置读不到，或括号与分号配不上时返回原因（含文件与行号）。
pub fn parse(path: &Path) -> Result<Parse, String> {
    let root = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut state = State {
        root: root.clone(),
        visited: HashSet::new(),
        files: 0,
        bytes: 0,
    };
    let mut warnings = Vec::new();
    let directives = load(path, &mut state, 0, &mut warnings)
        .ok_or_else(|| format!("读不到主配置 {}", path.display()))?;

    let mut sites = Vec::new();
    collect(&directives, &root, &mut sites);
    Ok(Parse { sites, warnings })
}

struct State {
    root: PathBuf,
    visited: HashSet<PathBuf>,
    files: usize,
    bytes: u64,
}

/// 读一个文件并解析成指令树，其中的 `include` 就地展开。
fn load(
    path: &Path,
    state: &mut State,
    depth: usize,
    warnings: &mut Vec<String>,
) -> Option<Vec<Directive>> {
    if depth > MAX_DEPTH {
        warnings.push(format!(
            "include 嵌套超过 {MAX_DEPTH} 层，{} 未展开",
            path.display()
        ));
        return None;
    }
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !state.visited.insert(key) {
        // 同一文件被引用两次：再展开一次只会得到重复指令，直接跳过。
        return Some(Vec::new());
    }
    if state.files >= MAX_FILES {
        warnings.push(format!("展开的文件数超过 {MAX_FILES} 个，其余未读入"));
        return None;
    }
    let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if state.bytes + size > MAX_BYTES {
        warnings.push(format!(
            "展开后的配置超过 {} MiB，{} 未读入",
            MAX_BYTES / 1024 / 1024,
            path.display()
        ));
        return None;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return None;
    };
    // 以实际读到的字节数为准：元信息拿不到或文件在两步之间变大时，预检会低估。
    let size = bytes.len() as u64;
    if state.bytes + size > MAX_BYTES {
        warnings.push(format!(
            "展开后的配置超过 {} MiB，{} 未读入",
            MAX_BYTES / 1024 / 1024,
            path.display()
        ));
        return None;
    }
    state.files += 1;
    state.bytes += size;

    let text = String::from_utf8_lossy(&bytes);
    let mut parser = Parser::new(&text, path);
    let mut directives = match parser.parse_block() {
        Ok(directives) => directives,
        Err(reason) => {
            // 语法错误收进告警：调用方既能展示站点，也能看到哪一行没写完整。
            warnings.push(reason);
            return Some(Vec::new());
        }
    };
    expand(&mut directives, state, depth, warnings);
    Some(directives)
}

/// 把 `include` 指令替换成被引用文件的指令。
fn expand(
    directives: &mut Vec<Directive>,
    state: &mut State,
    depth: usize,
    warnings: &mut Vec<String>,
) {
    let mut index = 0;
    while index < directives.len() {
        let directive = &directives[index];
        if directive.name == "include" && directive.block.is_none() {
            let pattern = directive.args.first().cloned().unwrap_or_default();
            let files = resolve_include(&pattern, state, warnings);
            let mut replacement = Vec::new();
            for file in files {
                if let Some(mut loaded) = load(&file, state, depth + 1, warnings) {
                    replacement.append(&mut loaded);
                }
            }
            // 通配符零匹配不算问题：nginx 自己也静默通过，站点目录还没放文件是常态。
            // 非通配的 include 缺失由 resolve_include 报警。
            directives.splice(index..=index, replacement);
            continue;
        }
        if let Some(block) = directives[index].block.as_mut() {
            // 块嵌套不消耗 include 深度：include 的层数是文件之间的引用链，
            // 与指令树有多深无关。原来的 `depth + 1` 让 8 层块之后的合法 include 被拒。
            expand(block, state, depth, warnings);
        }
        index += 1;
    }
}

/// include 的相对路径以主配置目录为基准（近似 nginx 的 prefix）。
fn resolve_include(pattern: &str, state: &State, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Vec::new();
    }
    let raw = PathBuf::from(pattern);
    let target = if raw.is_absolute() {
        raw
    } else {
        state.root.join(raw)
    };
    let (dir, mask) = match target.parent() {
        Some(parent) => (
            parent.to_path_buf(),
            target
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default(),
        ),
        None => (state.root.clone(), pattern.to_string()),
    };
    if !mask.contains(['*', '?']) {
        if target.is_file() {
            return vec![target];
        }
        warnings.push(format!("include 指向的文件不存在: {pattern}"));
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.path().is_file())
        .filter(|entry| {
            let name = entry.file_name();
            glob_match(&mask, &name.to_string_lossy())
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

/// 文件名通配：`*` 任意串、`?` 单个字符，其余按字面比较。
#[must_use]
pub fn glob_match(pattern: &str, name: &str) -> bool {
    fn walk(pattern: &[char], name: &[char]) -> bool {
        match pattern.split_first() {
            None => name.is_empty(),
            Some(('*', rest)) => {
                if walk(rest, name) {
                    return true;
                }
                match name.split_first() {
                    Some((_, tail)) => walk(pattern, tail),
                    None => false,
                }
            }
            Some(('?', rest)) => match name.split_first() {
                Some((_, tail)) => walk(rest, tail),
                None => false,
            },
            Some((expected, rest)) => match name.split_first() {
                Some((actual, tail)) if actual == expected => walk(rest, tail),
                _ => false,
            },
        }
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    walk(&pattern, &name)
}

/// 找 `http` 块里的 `server`；顶层直接出现的 `server` 也收，方便看非标准配置。
fn collect(directives: &[Directive], root: &Path, out: &mut Vec<Site>) {
    for directive in directives {
        match directive.name.as_str() {
            "http" | "stream" => {
                if let Some(block) = &directive.block {
                    // stream 的 server 是四层转发，没有域名与静态根，只有 listen 与 proxy_pass，
                    // 仍按同一模型展示，避免漏掉四层站点。
                    collect_servers(block, root, out);
                }
            }
            "server" => out.push(site_from(directive, root)),
            _ => {}
        }
    }
}

fn collect_servers(block: &[Directive], root: &Path, out: &mut Vec<Site>) {
    for directive in block {
        // `upstream` 里的 server 是上游成员，不是站点，落在下面的通配分支里跳过。
        if directive.name == "server" {
            out.push(site_from(directive, root));
        }
    }
}

fn site_from(server: &Directive, root: &Path) -> Site {
    let mut names = Vec::new();
    let mut listen = Vec::new();
    let mut static_root = None;
    let mut upstream = None;
    let mut ssl = false;
    let mut cert_files: Vec<String> = Vec::new();
    let mut key_files: Vec<String> = Vec::new();

    if let Some(block) = &server.block {
        for directive in block {
            match directive.name.as_str() {
                "server_name" => names.extend(directive.args.iter().cloned()),
                "listen" => {
                    let value = directive.args.join(" ");
                    if value.split_whitespace().any(|word| word == "ssl") {
                        ssl = true;
                    }
                    listen.push(value);
                }
                "root" => {
                    if static_root.is_none() {
                        static_root = directive.args.first().cloned();
                    }
                }
                "ssl_certificate" => {
                    ssl = true;
                    if let Some(path) = directive.args.first() {
                        cert_files.extend(resolve_config_path(path, root));
                    }
                }
                "ssl_certificate_key" => {
                    if let Some(path) = directive.args.first() {
                        key_files.extend(resolve_config_path(path, root));
                    }
                }
                "proxy_pass" => {
                    if upstream.is_none() {
                        upstream = directive.args.first().cloned();
                    }
                }
                "location" | "if" | "limit_except" => {
                    if let Some(inner) = &directive.block {
                        if upstream.is_none() {
                            upstream = first_proxy_pass(inner);
                        }
                        if static_root.is_none() {
                            static_root = first_root(inner);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // nginx 按顺序配对：第 n 条 ssl_certificate 对应第 n 条 ssl_certificate_key。
    let certs = cert_files
        .into_iter()
        .enumerate()
        .map(|(index, cert)| SiteCert {
            cert,
            key: key_files.get(index).cloned(),
        })
        .collect();

    Site {
        names,
        listen,
        root: static_root,
        upstream,
        ssl,
        certs,
        file: display_path(&server.file, root),
        line: server.line,
    }
}

fn first_proxy_pass(directives: &[Directive]) -> Option<String> {
    for directive in directives {
        if directive.name == "proxy_pass" {
            return directive.args.first().cloned();
        }
        if let Some(block) = &directive.block {
            if let Some(found) = first_proxy_pass(block) {
                return Some(found);
            }
        }
    }
    None
}

fn first_root(directives: &[Directive]) -> Option<String> {
    for directive in directives {
        if directive.name == "root" {
            return directive.args.first().cloned();
        }
        if let Some(block) = &directive.block {
            if let Some(found) = first_root(block) {
                return Some(found);
            }
        }
    }
    None
}

fn display_path(file: &Path, root: &Path) -> String {
    match file.strip_prefix(root) {
        Ok(relative) => path_to_forward_slashes(relative),
        Err(_) => path_to_forward_slashes(file),
    }
}

// ── 词法与语法 ──────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Open,
    Close,
    Semi,
    Eof,
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    last_line: usize,
    file: &'a Path,
    depth: usize,
    /// 每层未闭合块的起始行，用于在文件意外结束时点名。
    open_lines: Vec<usize>,
}

impl<'a> Parser<'a> {
    fn new(text: &str, file: &'a Path) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
            line: 1,
            last_line: 1,
            file,
            depth: 0,
            open_lines: Vec::new(),
        }
    }

    fn parse_block(&mut self) -> Result<Vec<Directive>, String> {
        self.depth += 1;
        let result = self.block_body();
        self.depth -= 1;
        result
    }

    fn block_body(&mut self) -> Result<Vec<Directive>, String> {
        let mut out = Vec::new();
        loop {
            match self.next_token()? {
                Token::Eof => {
                    if self.depth > 1 {
                        let start = self.open_lines.last().copied().unwrap_or(self.line);
                        return Err(self.error(start, "块没有收尾：文件结束时仍有未闭合的花括号"));
                    }
                    return Ok(out);
                }
                Token::Close => return Ok(out),
                Token::Semi => {}
                Token::Open => {
                    return Err(self.error(self.last_line, "多出一个 `{`"));
                }
                Token::Word(name) => {
                    let line = self.last_line;
                    let mut args = Vec::new();
                    loop {
                        match self.next_token()? {
                            Token::Word(word) => args.push(word),
                            Token::Semi => {
                                out.push(Directive {
                                    name,
                                    args,
                                    block: None,
                                    file: self.file.to_path_buf(),
                                    line,
                                });
                                break;
                            }
                            Token::Open => {
                                self.open_lines.push(line);
                                let block = self.parse_block()?;
                                self.open_lines.pop();
                                out.push(Directive {
                                    name,
                                    args,
                                    block: Some(block),
                                    file: self.file.to_path_buf(),
                                    line,
                                });
                                break;
                            }
                            Token::Close => {
                                return Err(
                                    self.error(line, &format!("指令 `{name}` 缺少结尾的分号"))
                                );
                            }
                            Token::Eof => {
                                return Err(self.error(
                                    line,
                                    &format!("指令 `{name}` 直到文件结束都没有收尾"),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    fn next_token(&mut self) -> Result<Token, String> {
        loop {
            while let Some(&ch) = self.chars.get(self.pos) {
                if ch == '\n' {
                    self.line += 1;
                    self.pos += 1;
                } else if ch.is_whitespace() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            match self.chars.get(self.pos) {
                None => return Ok(Token::Eof),
                Some('#') => {
                    while let Some(&ch) = self.chars.get(self.pos) {
                        self.pos += 1;
                        if ch == '\n' {
                            self.line += 1;
                            break;
                        }
                    }
                }
                Some('{') => {
                    self.pos += 1;
                    return Ok(Token::Open);
                }
                Some('}') => {
                    self.pos += 1;
                    return Ok(Token::Close);
                }
                Some(';') => {
                    self.pos += 1;
                    return Ok(Token::Semi);
                }
                Some(_) => break self.read_word(),
            }
        }
    }

    fn read_word(&mut self) -> Result<Token, String> {
        let start = self.line;
        self.last_line = start;
        let mut word = String::new();
        let mut quote: Option<char> = None;
        let mut escaped = false;
        while let Some(&ch) = self.chars.get(self.pos) {
            match quote {
                Some(_) if escaped => {
                    // 反斜杠只保护下一个字符：`\"` 不结束引号，换行照常计数。
                    if ch == '\n' {
                        self.line += 1;
                    }
                    word.push(ch);
                    escaped = false;
                    self.pos += 1;
                }
                Some(q) => {
                    if ch == '\\' {
                        word.push(ch);
                        escaped = true;
                        self.pos += 1;
                    } else if ch == q {
                        quote = None;
                        self.pos += 1;
                    } else {
                        if ch == '\n' {
                            self.line += 1;
                        }
                        word.push(ch);
                        self.pos += 1;
                    }
                }
                None => {
                    if ch == '"' || ch == '\'' {
                        quote = Some(ch);
                        self.pos += 1;
                    } else if ch.is_whitespace() || ch == ';' || ch == '{' || ch == '}' {
                        break;
                    } else if ch == '#' {
                        // nginx 里 `#` 在引号外任意位置都开始注释（`root /a#b;` 也是）。
                        break;
                    } else {
                        word.push(ch);
                        self.pos += 1;
                    }
                }
            }
        }
        if quote.is_some() {
            return Err(self.error(start, "引号没有闭合"));
        }
        Ok(Token::Word(word))
    }

    fn error(&self, line: usize, message: &str) -> String {
        format!("{}:{line}: {message}", self.file.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("建目录");
        }
        std::fs::write(&path, text).expect("写配置");
        path
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gugu-nginx-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    const MAIN: &str = r#"
events { worker_connections 1024; }
http {
    include       mime.types;
    include       conf.d/*.conf;
    server {
        listen       80;
        server_name  example.com www.example.com;
        root         /var/www/html;
        location /api/ { proxy_pass http://127.0.0.1:8080; }
    }
}
"#;

    #[test]
    fn servers_are_extracted_with_their_source_file() {
        let dir = temp("basic");
        write(&dir, "mime.types", "");
        write(&dir, "nginx.conf", MAIN);
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        assert_eq!(parsed.sites.len(), 1);
        let site = &parsed.sites[0];
        assert_eq!(site.names, vec!["example.com", "www.example.com"]);
        assert_eq!(site.listen, vec!["80"]);
        assert_eq!(site.root.as_deref(), Some("/var/www/html"));
        assert_eq!(site.upstream.as_deref(), Some("http://127.0.0.1:8080"));
        assert!(!site.ssl);
        assert_eq!(site.file, "nginx.conf", "主文件里的 server 指向主文件");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn includes_are_expanded_in_place() {
        let dir = temp("include");
        write(&dir, "mime.types", "");
        write(
            &dir,
            "conf.d/a.conf",
            "server { listen 8080; server_name a.test; }\n",
        );
        write(
            &dir,
            "conf.d/b.conf",
            "server { listen 8443 ssl; server_name b.test; ssl_certificate /c.pem; }\n",
        );
        write(&dir, "nginx.conf", MAIN);
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        let names: Vec<&str> = parsed
            .sites
            .iter()
            .filter_map(|site| site.names.first().map(String::as_str))
            .collect();
        assert_eq!(names, vec!["a.test", "b.test", "example.com"]);
        let secure = parsed
            .sites
            .iter()
            .find(|site| site.names.first().is_some_and(|name| name == "b.test"))
            .expect("b.test 在站点里");
        assert!(secure.ssl);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_single_include_is_a_warning_not_a_failure() {
        let dir = temp("missing");
        write(
            &dir,
            "nginx.conf",
            "http {\n  include ghost.conf;\n  server { listen 80; server_name a.test; }\n}\n",
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("缺文件不应失败");
        assert_eq!(parsed.sites.len(), 1);
        assert!(parsed
            .warnings
            .iter()
            .any(|text| text.contains("ghost.conf")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_glob_include_without_matches_is_silent() {
        // nginx 对通配 include 零匹配静默通过，站点目录还没放文件是常态。
        let dir = temp("glob-empty");
        write(
            &dir,
            "nginx.conf",
            "http {\n  include streams-enabled/*.conf;\n  server { listen 80; server_name a.test; }\n}\n",
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        assert_eq!(parsed.sites.len(), 1);
        assert!(
            parsed.warnings.is_empty(),
            "不应产生告警：{:?}",
            parsed.warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn comments_quotes_and_variables_survive_the_lexer() {
        let dir = temp("lexer");
        write(
            &dir,
            "nginx.conf",
            r#"
# 顶层注释
http {
    server {
        listen 80;   # 行尾注释
        server_name "a.test" 'b.test';
        root /var/www/$host;
        add_header X-Note "a;b{c}";
    }
}
"#,
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        let site = &parsed.sites[0];
        assert_eq!(site.names, vec!["a.test", "b.test"]);
        assert_eq!(site.root.as_deref(), Some("/var/www/$host"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unbalanced_brace_is_reported_with_the_line() {
        let dir = temp("broken");
        write(
            &dir,
            "nginx.conf",
            "http {\n  server {\n    listen 80;\n}\n",
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("解析错误收在告警里");
        assert!(parsed.sites.is_empty());
        assert!(
            parsed
                .warnings
                .iter()
                .any(|text| text.contains("块没有收尾") && text.contains(":1:")),
            "{:?}",
            parsed.warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_file_included_twice_is_expanded_once() {
        let dir = temp("twice");
        write(
            &dir,
            "conf.d/a.conf",
            "server { listen 80; server_name a.test; }\n",
        );
        write(
            &dir,
            "nginx.conf",
            "http {\n  include conf.d/a.conf;\n  include conf.d/a.conf;\n}\n",
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        assert_eq!(parsed.sites.len(), 1, "重复 include 只应展开一次");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// include 的深度是文件引用链，不应把指令树的块嵌套也算进去。
    #[test]
    fn include_depth_counts_files_not_blocks() {
        let dir = temp("deep");
        write(
            &dir,
            "sites/a.conf",
            "server { listen 80; server_name deep.test; }\n",
        );
        let mut config = String::new();
        for _ in 0..10 {
            config.push_str("nest {\n");
        }
        config.push_str("include sites/a.conf;\n");
        for _ in 0..10 {
            config.push_str("}\n");
        }
        write(&dir, "nginx.conf", &config);
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        assert!(
            !parsed.warnings.iter().any(|text| text.contains("嵌套超过")),
            "10 层块里的 include 不该被当成深层 include：{:?}",
            parsed.warnings
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn escaped_quotes_stay_inside_the_string() {
        let dir = temp("escape");
        write(
            &dir,
            "nginx.conf",
            "server { listen 80; server_name \"a\\\"b.test\"; }\n",
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        assert_eq!(
            parsed.sites[0].names,
            vec![r#"a\"b.test"#.to_string()],
            "反斜杠引号不应提前结束字符串"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// nginx 的 `#` 在引号外任意位置都开始注释，不只是词首。
    #[test]
    fn a_hash_starts_a_comment_even_mid_word() {
        let dir = temp("hash");
        write(
            &dir,
            "nginx.conf",
            "server { listen 80; server_name a.test#尾注释\n; }\n",
        );
        let parsed = parse(&dir.join("nginx.conf")).expect("应能解析");
        assert_eq!(parsed.sites[0].names, vec!["a.test".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn glob_matching_handles_star_and_question_mark() {
        assert!(glob_match("*.conf", "a.conf"));
        assert!(glob_match("site?.conf", "site1.conf"));
        assert!(!glob_match("site?.conf", "site10.conf"));
        assert!(!glob_match("*.conf", "a.txt"));
        assert!(glob_match("*", "anything"));
    }
}
