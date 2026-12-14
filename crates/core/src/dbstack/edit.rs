//! 配置写入：备份 → 落盘 → 读回比对 → 重新巡检。
//!
//! 数据库没有 `nginx -t` 那样的通用校验命令：`mysqld --validate-config` 只覆盖 MySQL 8，
//! PostgreSQL 与 Redis 都没有 dry-run。因此这里不承诺「语法校验」，只保证落盘可靠：
//! 写入后读回文件与提交内容逐字节比对，再重新巡检一次；任一步失败就回滚到原件。
//! 新配置要到实例重启时才生效，关键参数（端口、监听地址、数据目录）都属这一类。
//!
//! 可写范围与预览一致，限定在实例主配置所在目录。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::path_to_forward_slashes;
use crate::GuguError;

use super::{DbStack, Engine, Finding, Instance, MAX_CONFIG};

/// 同一个配置文件保留的备份份数。
const KEEP_BACKUPS: usize = 10;
/// 备份文件标记：清理时按它识别。
const BACKUP_MARK: &str = ".gugu-bak-";

/// 写入结果：落盘路径、留底文件与写后巡检结论。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSaved {
    pub path: String,
    /// 写入前的原件，出问题时可以直接拿它还原。
    pub backup: String,
    /// 写后巡检的结论：解析通过才会走到这里。
    pub findings: Vec<Finding>,
}

impl DbStack {
    /// 写入实例配置。
    ///
    /// # Errors
    /// 写开关关闭时返回 [`GuguError::DbReadOnly`]；实例不存在、配置项本身有误、
    /// 目标文件不在配置目录内或内容过大时返回对应原因；写入后解析失败会先回滚，
    /// 再返回 [`GuguError::ConfigInvalid`]。
    pub fn save_config(
        &self,
        name: &str,
        path: Option<&str>,
        content: &str,
    ) -> crate::Result<ConfigSaved> {
        if !self.write {
            return Err(GuguError::DbReadOnly);
        }
        let instance = self.find(name)?;
        if instance.engine == Engine::Sqlite {
            return Err(GuguError::BadRequest(
                "SQLite 是二进制数据库文件，没有可编辑的文本配置".to_string(),
            ));
        }
        if let Some(problem) = &instance.problem {
            return Err(GuguError::ConfigInvalid(problem.clone()));
        }
        let target = super::resolve_config_path(instance, path)?;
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
        // 配置属于数据库运行账户时，换主会让服务拒绝启动；保留属主与权限位。
        crate::atomic::replace_preserving(&target, content.as_bytes())?;

        // 落盘内容与提交内容必须一致：磁盘满、编码与编辑器差异都可能在读回时暴露。
        let written = std::fs::read(&target);
        if written.ok().as_deref() != Some(content.as_bytes()) {
            let restored = rollback(&target, &original, &backup);
            return Err(GuguError::DbFailed(format!(
                "{} 写入后再读回的内容与提交内容不一致，{}",
                path_to_forward_slashes(&target),
                rollback_note(restored, &backup)
            )));
        }

        match self.check(name) {
            Ok(report) => {
                prune_backups(&target);
                Ok(ConfigSaved {
                    path: path_to_forward_slashes(&target),
                    backup: path_to_forward_slashes(&backup),
                    findings: report.findings,
                })
            }
            Err(error) => {
                let restored = rollback(&target, &original, &backup);
                Err(GuguError::ConfigInvalid(format!(
                    "写入后巡检失败，{}: {error}",
                    rollback_note(restored, &backup)
                )))
            }
        }
    }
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
    Err(GuguError::DbFailed(format!(
        "{} 的备份名连续 100 次冲突，检查目录里是否堆积了旧备份",
        path_to_forward_slashes(target)
    )))
}

/// 回滚：原件写回目标文件，同时删掉这次留下的备份。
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

/// 实例的配置目标：缺省主配置，相对路径以主配置目录为基准。
pub(super) fn target_of(instance: &Instance, path: Option<&str>) -> crate::Result<PathBuf> {
    let config_path = instance.config.as_deref().ok_or_else(|| {
        GuguError::ConfigInvalid(format!("实例「{}」没有配置路径", instance.name))
    })?;
    let base = Path::new(config_path)
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let target = match path.map(str::trim).filter(|value| !value.is_empty()) {
        Some(requested) => {
            let candidate = Path::new(requested);
            if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                base.join(candidate)
            }
        }
        None => PathBuf::from(config_path),
    };
    super::confined(config_path, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbstack::DbStackConfig;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gugu-dbstack-edit-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    fn stack(dir: &Path, config_name: &str, writable: bool) -> DbStack {
        let config = dir.join(config_name);
        DbStack::new(&DbStackConfig {
            write: writable,
            instances: vec![crate::dbstack::InstanceConfig {
                name: "main".to_string(),
                kind: Some("redis".to_string()),
                config: Some(config),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    #[test]
    fn writing_is_refused_when_the_switch_is_off() {
        let dir = temp("readonly");
        std::fs::write(dir.join("redis.conf"), "port 6379\n").expect("写配置");
        let stack = stack(&dir, "redis.conf", false);
        let error = stack
            .save_config("main", None, "port 6380\n")
            .expect_err("只读应被拒");
        assert!(matches!(error, GuguError::DbReadOnly), "{error}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_path_outside_the_config_dir_is_refused() {
        let dir = temp("outside");
        std::fs::write(dir.join("redis.conf"), "port 6379\n").expect("写配置");
        let stack = stack(&dir, "redis.conf", true);
        let error = stack
            .save_config("main", Some("../escape.conf"), "port 6380\n")
            .expect_err("越界应被拒");
        assert!(matches!(error, GuguError::DbPathDenied(_)), "{error}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_good_edit_lands_and_leaves_a_backup() {
        let dir = temp("good");
        std::fs::write(dir.join("redis.conf"), "port 6379\n").expect("写配置");
        let stack = stack(&dir, "redis.conf", true);
        let saved = stack
            .save_config("main", None, "port 6380\n")
            .expect("应写入成功");
        let text = std::fs::read_to_string(dir.join("redis.conf")).expect("读回");
        assert!(text.contains("6380"), "{text}");
        assert!(saved.path.ends_with("redis.conf"), "{}", saved.path);
        assert!(Path::new(&saved.backup).is_file(), "留底文件应存在");
        let kept = std::fs::read_to_string(&saved.backup).expect("读留底");
        assert_eq!(kept, "port 6379\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 数据库配置常属于 postgres / mysql 账户；写入后不能换主或放宽权限。
    #[cfg(unix)]
    #[test]
    fn saving_keeps_the_config_files_owner_and_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = temp("mode");
        let target = dir.join("redis.conf");
        std::fs::write(&target, "port 6379\n").expect("写配置");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640))
            .expect("设置权限");
        let before = std::fs::metadata(&target).expect("元信息");

        let stack = stack(&dir, "redis.conf", true);
        stack
            .save_config("main", None, "port 6380\n")
            .expect("应写入成功");
        let after = std::fs::metadata(&target).expect("元信息");
        assert_eq!(after.mode() & 0o777, 0o640, "权限位必须保留");
        assert_eq!(after.uid(), before.uid(), "属主必须保留");
        assert_eq!(after.gid(), before.gid(), "属组必须保留");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_rollback_restores_the_original_and_drops_the_backup() {
        let dir = temp("rollback");
        let target = dir.join("redis.conf");
        std::fs::write(&target, "changed\n").expect("写新内容");
        let backup = dir.join(format!("redis.conf{BACKUP_MARK}20261128-000000"));
        std::fs::write(&backup, "original\n").expect("写留底");
        rollback(&target, b"original\n", &backup);
        assert_eq!(
            std::fs::read_to_string(&target).expect("读回"),
            "original\n"
        );
        assert!(!backup.exists(), "回滚后留底应删除");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn old_backups_are_pruned() {
        let dir = temp("prune");
        let target = dir.join("redis.conf");
        std::fs::write(&target, "port 6379\n").expect("写配置");
        for index in 0..20 {
            std::fs::write(
                dir.join(format!("redis.conf{BACKUP_MARK}20200101-000000-{index}")),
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
                    .starts_with(&format!("redis.conf{BACKUP_MARK}"))
            })
            .count();
        assert_eq!(left, KEEP_BACKUPS);
        std::fs::remove_dir_all(&dir).ok();
    }
}
