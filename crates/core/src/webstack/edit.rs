//! 校验、重载与配置读写。
//!
//! 三件事各自对应一个动作：
//! - 校验：`nginx -t -c <配置>` / `caddy validate --config <Caddyfile> --adapter caddyfile`
//! - 重载：`nginx -s reload -c <配置>` / `caddy reload --config <Caddyfile>`
//! - 写配置：备份 → 写入 → 校验 → 失败回滚
//!
//! 可写范围限定在实例主配置所在目录（`sites-enabled` 这类软链解析后仍要落在这个目录里），
//! 命令一律以固定二进制加固定参数直接执行，不经 shell。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::path_to_forward_slashes;
use crate::exec;
use crate::GuguError;

use super::{CheckReport, ConfigFile, ConfigSaved, Instance, WebStack};

/// 校验的时限：大配置在慢盘上也就几百毫秒，给足余量。
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// 重载的时限：nginx 发信号即返回，caddy 要等管理接口应答。
const RELOAD_TIMEOUT: Duration = Duration::from_secs(20);
/// 单个配置文件的读写上限。
const MAX_CONFIG: u64 = 2 * 1024 * 1024;
/// 同一个配置文件保留的备份份数。
const KEEP_BACKUPS: usize = 10;
/// 备份文件标记：列表与清理都按它识别。
pub const BACKUP_MARK: &str = ".gugu-bak-";

impl WebStack {
    /// 校验实例配置，成功与失败都返回报告：失败原因就在 `output` 里。
    ///
    /// # Errors
    /// 实例不存在、配置项本身有误或命令起不来时返回错误。
    pub fn test(&self, name: &str) -> crate::Result<CheckReport> {
        let instance = self.find(name)?;
        self.check(instance)
    }

    /// 让运行中的实例重新加载配置。
    ///
    /// # Errors
    /// 只读模式返回 [`GuguError::WebReadOnly`]；命令起不来或退出码非零时
    /// 返回 [`GuguError::WebFailed`]，正文是工具输出。
    pub fn reload(&self, name: &str) -> crate::Result<CheckReport> {
        let instance = self.find(name)?;
        self.ensure_write()?;
        if let Some(problem) = &instance.problem {
            return Err(GuguError::ConfigInvalid(problem.clone()));
        }
        let args = reload_args(instance);
        let command = command_line(&instance.binary, &args);
        let exec = exec::exec_in(
            &instance.binary,
            &args,
            RELOAD_TIMEOUT,
            &working_dir(instance),
        )
        .map_err(|reason| GuguError::WebFailed(format!("{command} 执行失败: {reason}")))?;
        if !exec.succeeded() {
            let detail = if exec.text.is_empty() {
                format!("退出码 {:?}", exec.code)
            } else {
                exec.text
            };
            return Err(GuguError::WebFailed(format!("{command} 失败: {detail}")));
        }
        Ok(CheckReport {
            ok: true,
            command,
            output: exec.text,
            elapsed_ms: exec.elapsed_ms,
        })
    }

    /// 读配置文本；缺省读主配置。
    ///
    /// # Errors
    /// 实例不存在、路径越界、文件读不到或不是 UTF-8 文本时返回错误。
    pub fn read(&self, name: &str, path: Option<&str>) -> crate::Result<ConfigFile> {
        let instance = self.find(name)?;
        let target = resolve_target(instance, path)?;
        if !target.is_file() {
            return Err(GuguError::NotFound(format!(
                "配置文件不存在: {}",
                path_to_forward_slashes(&target)
            )));
        }
        let file = std::fs::File::open(&target)?;
        let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG).read_to_end(&mut bytes)?;
        let content = String::from_utf8(bytes).map_err(|_| {
            GuguError::InvalidPath(format!(
                "{} 不是 UTF-8 文本，面板不提供这类文件的编辑",
                path_to_forward_slashes(&target)
            ))
        })?;
        Ok(ConfigFile {
            path: path_to_forward_slashes(&target),
            content,
            truncated: size > MAX_CONFIG,
            bytes: size,
        })
    }

    /// 写入配置：先备份，再写入并校验，校验失败自动回滚。
    ///
    /// # Errors
    /// 只读模式返回 [`GuguError::WebReadOnly`]；路径越界返回
    /// [`GuguError::WebPathDenied`]；写入后校验失败返回
    /// [`GuguError::ConfigInvalid`]，正文含工具输出。
    pub fn save(
        &self,
        name: &str,
        path: Option<&str>,
        content: &str,
    ) -> crate::Result<ConfigSaved> {
        self.ensure_write()?;
        let instance = self.find(name)?;
        let target = resolve_target(instance, path)?;
        if !target.is_file() {
            return Err(GuguError::NotFound(format!(
                "配置文件不存在，只能修改已有文件: {}",
                path_to_forward_slashes(&target)
            )));
        }
        if content.len() as u64 > MAX_CONFIG {
            return Err(GuguError::InvalidPath(format!(
                "内容超过 {} MiB，面板不接收这么大的配置文件",
                MAX_CONFIG / 1024 / 1024
            )));
        }
        let original = std::fs::read(&target)?;
        let backup = reserve_backup(&target)?;
        std::fs::copy(&target, &backup)?;
        // 配置通常属于 www-data / nginx 等账户：必须保留属主与权限位，
        // 否则服务在下次重载时可能无权读取。
        write_target(&target, content)?;

        match self.check(instance) {
            Ok(report) if report.ok => {
                prune_backups(&target);
                Ok(ConfigSaved {
                    path: path_to_forward_slashes(&target),
                    backup: path_to_forward_slashes(&backup),
                    check: report,
                })
            }
            Ok(report) => {
                let restored = rollback(&target, &original, &backup);
                Err(GuguError::ConfigInvalid(rollback_message(
                    restored,
                    &backup,
                    &report.output,
                )))
            }
            Err(error) => {
                if !rollback(&target, &original, &backup) {
                    tracing::error!(
                        "回滚 {} 失败；原内容保留在 {}，请手工恢复",
                        path_to_forward_slashes(&target),
                        path_to_forward_slashes(&backup)
                    );
                }
                Err(error)
            }
        }
    }

    fn ensure_write(&self) -> crate::Result<()> {
        if self.write {
            Ok(())
        } else {
            Err(GuguError::WebReadOnly)
        }
    }

    /// 校验命令按引擎分派；成功与失败都以报告形式返回。
    fn check(&self, instance: &Instance) -> crate::Result<CheckReport> {
        if let Some(problem) = &instance.problem {
            return Err(GuguError::ConfigInvalid(problem.clone()));
        }
        let args = check_args(instance);
        let command = command_line(&instance.binary, &args);
        let exec = exec::exec_in(
            &instance.binary,
            &args,
            CHECK_TIMEOUT,
            &working_dir(instance),
        )
        .map_err(|reason| GuguError::WebFailed(format!("{command} 执行失败: {reason}")))?;
        Ok(CheckReport {
            ok: exec.succeeded(),
            command,
            output: exec.text,
            elapsed_ms: exec.elapsed_ms,
        })
    }
}

/// 命令的工作目录：nginx 的相对路径按 prefix 解析，便携版的 prefix 就是二进制所在目录。
fn working_dir(instance: &Instance) -> PathBuf {
    instance
        .binary
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_arg(instance: &Instance) -> String {
    instance.config.display().to_string()
}

fn check_args(instance: &Instance) -> Vec<String> {
    if instance.engine.is_nginx_family() {
        vec!["-t".to_string(), "-c".to_string(), config_arg(instance)]
    } else {
        vec![
            "validate".to_string(),
            "--config".to_string(),
            config_arg(instance),
            "--adapter".to_string(),
            "caddyfile".to_string(),
        ]
    }
}

fn reload_args(instance: &Instance) -> Vec<String> {
    if instance.engine.is_nginx_family() {
        vec![
            "-s".to_string(),
            "reload".to_string(),
            "-c".to_string(),
            config_arg(instance),
        ]
    } else {
        let mut args = vec![
            "reload".to_string(),
            "--config".to_string(),
            config_arg(instance),
            "--adapter".to_string(),
            "caddyfile".to_string(),
        ];
        if let Some(admin) = &instance.admin {
            args.push("--address".to_string());
            args.push(admin.clone());
        }
        args
    }
}

/// 命令回显：带空格的参数加引号，贴进终端即可复现。
fn command_line(binary: &Path, args: &[String]) -> String {
    let mut out = path_to_forward_slashes(binary);
    for arg in args {
        out.push(' ');
        if arg.contains(' ') {
            out.push('"');
            out.push_str(arg);
            out.push('"');
        } else {
            out.push_str(arg);
        }
    }
    out
}

/// 目标文件解析：缺省主配置，相对路径以主配置目录为基准，结果必须落在配置目录内。
///
/// 先做词法规范化（折叠 `.` 与 `..`）挡掉明显的越界，再取真实路径挡掉指向外部的软链。
fn resolve_target(instance: &Instance, path: Option<&str>) -> crate::Result<PathBuf> {
    let base = instance
        .config
        .parent()
        .ok_or_else(|| {
            GuguError::InvalidPath(format!("实例 {} 的 config 没有父目录", instance.name))
        })?
        .to_path_buf();
    let requested = match path.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => {
            let raw = PathBuf::from(value);
            if raw.is_absolute() {
                raw
            } else {
                base.join(raw)
            }
        }
        None => instance.config.clone(),
    };
    let root = std::fs::canonicalize(&base)?;
    let lexical = lexical_path(&requested);
    if !lexical.starts_with(lexical_path(&base)) {
        return Err(GuguError::WebPathDenied(path_to_forward_slashes(
            &requested,
        )));
    }
    let resolved = canonical_or_parent(&requested).unwrap_or(lexical);
    if !resolved.starts_with(&root) {
        return Err(GuguError::WebPathDenied(path_to_forward_slashes(
            &requested,
        )));
    }
    Ok(resolved)
}

/// 纯词法规范化：只折叠 `.` 与 `..`，不碰文件系统。
fn lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// 文件存在时取真实路径（软链跟随）；不存在时规范化父目录再拼回文件名。
fn canonical_or_parent(path: &Path) -> Option<PathBuf> {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return Some(resolved);
    }
    let parent = path.parent()?;
    let name = path.file_name()?;
    std::fs::canonicalize(parent).ok().map(|dir| dir.join(name))
}

/// 预留一个不冲突的备份名：`<文件名>.gugu-bak-<时间戳>`，同一秒内重复时加序号。
fn reserve_backup(target: &Path) -> crate::Result<PathBuf> {
    let name = target
        .file_name()
        .ok_or_else(|| GuguError::InvalidPath(path_to_forward_slashes(target)))?;
    let dir = target
        .parent()
        .ok_or_else(|| GuguError::InvalidPath(path_to_forward_slashes(target)))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let stem = format!("{}{BACKUP_MARK}{stamp}", name.to_string_lossy());
    for index in 0..100 {
        let candidate = if index == 0 {
            dir.join(&stem)
        } else {
            dir.join(format!("{stem}-{index}"))
        };
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(GuguError::WebFailed(format!(
        "{} 的备份名连续 100 次冲突，检查目录里是否堆积了旧备份",
        path_to_forward_slashes(target)
    )))
}

/// 原子替换且保留属主与权限位；Web 服务器的配置常属于独立运行账户。
fn write_target(target: &Path, content: &str) -> crate::Result<()> {
    crate::atomic::replace_preserving(target, content.as_bytes()).map_err(GuguError::Io)
}

fn rollback(target: &Path, original: &[u8], backup: &Path) -> bool {
    let restored = crate::atomic::replace_preserving(target, original).is_ok();
    if restored {
        let _ = std::fs::remove_file(backup);
    }
    restored
}

fn rollback_note(restored: bool, backup: &Path) -> String {
    if restored {
        "已回滚到原内容".to_string()
    } else {
        format!(
            "回滚失败；原内容保留在 {}，请手工恢复",
            path_to_forward_slashes(backup)
        )
    }
}

fn rollback_message(restored: bool, backup: &Path, output: &str) -> String {
    format!(
        "写入后校验未通过，{}:\n{output}",
        rollback_note(restored, backup)
    )
}

/// 只保留最近的 [`KEEP_BACKUPS`] 份备份，更早的删掉。
fn prune_backups(target: &Path) {
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return;
    };
    let prefix = format!("{}{BACKUP_MARK}", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut backups: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry.path().is_file() && entry.file_name().to_string_lossy().starts_with(&prefix)
        })
        .map(|entry| entry.path())
        .collect();
    backups.sort();
    while backups.len() > KEEP_BACKUPS {
        let oldest = backups.remove(0);
        let _ = std::fs::remove_file(oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webstack::{Engine, Instance};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gugu-webstack-edit-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    fn stack(dir: &Path, writable: bool) -> WebStack {
        let config = dir.join("nginx.conf");
        std::fs::write(&config, "http { server { listen 80; } }\n").expect("写配置");
        std::fs::create_dir_all(dir.join("sites-enabled")).expect("建子目录");
        WebStack::new(&super::super::WebStackConfig {
            write: writable,
            instances: vec![super::super::InstanceConfig {
                name: "main".to_string(),
                kind: Some("nginx".to_string()),
                // 用测试可执行文件充当二进制：它确实存在，但会把参数当作测试名而失败。
                binary: Some(std::env::current_exe().expect("当前可执行文件")),
                config: Some(config),
                admin: None,
            }],
        })
    }

    #[test]
    fn a_path_outside_the_config_dir_is_refused() {
        let dir = temp("outside");
        let stack = stack(&dir, true);
        let instance = stack.find("main").expect("实例存在");
        let error = resolve_target(instance, Some("../../etc/passwd")).expect_err("越界应被拒");
        assert!(matches!(error, GuguError::WebPathDenied(_)), "{error}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_relative_path_is_resolved_below_the_config_dir() {
        let dir = temp("relative");
        let stack = stack(&dir, true);
        let instance = stack.find("main").expect("实例存在");
        let target = resolve_target(instance, Some("sites-enabled/a.conf")).expect("应放行");
        assert!(
            target.ends_with("sites-enabled/a.conf"),
            "{}",
            target.display()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn writing_is_refused_when_the_switch_is_off() {
        let dir = temp("readonly");
        let stack = stack(&dir, false);
        let error = stack
            .save("main", None, "http {}\n")
            .expect_err("只读应被拒");
        assert!(matches!(error, GuguError::WebReadOnly), "{error}");
        let error = stack.reload("main").expect_err("只读应被拒");
        assert!(matches!(error, GuguError::WebReadOnly), "{error}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 配置属于 www-data 之类的账户时，写入后不能换主或放宽权限。
    #[cfg(unix)]
    #[test]
    fn writing_keeps_the_config_files_owner_and_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = temp("mode");
        let target = dir.join("nginx.conf");
        std::fs::write(&target, "old").expect("写配置");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640))
            .expect("设置权限");
        let before = std::fs::metadata(&target).expect("元信息");

        write_target(&target, "new").expect("写入");
        assert_eq!(std::fs::read_to_string(&target).expect("读回"), "new");
        let after = std::fs::metadata(&target).expect("元信息");
        assert_eq!(after.mode() & 0o777, 0o640, "权限位必须保留");
        assert_eq!(after.uid(), before.uid(), "属主必须保留");
        assert_eq!(after.gid(), before.gid(), "属组必须保留");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn backups_are_named_after_the_file_and_pruned() {
        let dir = temp("backup");
        let target = dir.join("nginx.conf");
        std::fs::write(&target, "a").expect("写");
        let backup = reserve_backup(&target).expect("预留备份名");
        assert!(backup
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("nginx.conf.gugu-bak-")));
        std::fs::write(&backup, "b").expect("写备份");
        for index in 0..20 {
            std::fs::write(
                dir.join(format!("nginx.conf{BACKUP_MARK}20200101-000000-{index}")),
                "old",
            )
            .expect("写旧备份");
        }
        prune_backups(&target);
        let left = std::fs::read_dir(&dir)
            .expect("读目录")
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("nginx.conf{BACKUP_MARK}"))
            })
            .count();
        assert_eq!(left, KEEP_BACKUPS);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reading_a_binary_file_is_refused_instead_of_mangled() {
        let dir = temp("binary");
        let stack = stack(&dir, false);
        let bad = dir.join("bad.conf");
        std::fs::write(&bad, [0xff, 0xfe, 0x00, 0x01]).expect("写二进制");
        let error = stack
            .read("main", Some("bad.conf"))
            .expect_err("非 UTF-8 应被拒");
        assert!(error.to_string().contains("UTF-8"), "{error}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_check_command_follows_the_engine() {
        let instance = Instance {
            name: "main".to_string(),
            engine: Engine::Nginx,
            binary: PathBuf::from("/usr/sbin/nginx"),
            config: PathBuf::from("/etc/nginx/nginx.conf"),
            admin: None,
            configured: true,
            problem: None,
        };
        assert_eq!(
            check_args(&instance),
            vec!["-t", "-c", "/etc/nginx/nginx.conf"]
        );
        let caddy = Instance {
            engine: Engine::Caddy,
            binary: PathBuf::from("/usr/bin/caddy"),
            config: PathBuf::from("/etc/caddy/Caddyfile"),
            admin: Some("http://127.0.0.1:2019".to_string()),
            ..instance
        };
        assert_eq!(
            check_args(&caddy),
            vec![
                "validate",
                "--config",
                "/etc/caddy/Caddyfile",
                "--adapter",
                "caddyfile"
            ]
        );
        let args = reload_args(&caddy);
        assert!(args.contains(&"--address".to_string()));
        assert!(args.contains(&"http://127.0.0.1:2019".to_string()));
    }
}
