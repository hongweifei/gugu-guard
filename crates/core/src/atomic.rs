//! 原子写文件：同目录临时文件写完并落盘后改名替换。
//!
//! 配置、审计与退出日志都在原有内容上整篇重写。直接 `fs::write` 先截断再写，
//! 中途失败（磁盘满、进程被杀、断电）会留下半个文件，下次启动读到的就是坏配置或
//! 只剩一半的审计记录。临时文件与目标同目录，改名因此是同一文件系统内的原子替换。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// 把 `content` 完整写进 `path`，成功时目标要么是旧内容、要么是新内容。
///
/// 目标已存在时沿用它的权限位：配置文件常以 0600 保存 API Key，替换后掉成
/// 默认权限会把密钥暴露给同机其他用户。
pub(crate) fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(path, content, None)
}

/// 同 [`write`]，但新文件以 `0600` 落盘（Unix）；用于私钥与账户凭据这类新文件。
#[cfg(unix)]
pub(crate) fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(path, content, Some(0o600))
}

#[cfg(not(unix))]
pub(crate) fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(path, content, None)
}

fn write_impl(path: &Path, content: &[u8], mode: Option<u32>) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let (temp, mut file) = create_temp(parent, &name)?;

    let written = (|| -> io::Result<()> {
        set_permissions(&temp, path, mode)?;
        file.write_all(content)?;
        file.sync_all()
    })();
    drop(file);

    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// 临时文件的权限：显式指定的最优先，否则沿用目标的现有权限。
#[cfg(unix)]
fn set_permissions(temp: &Path, target: &Path, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let permissions = match mode {
        Some(mode) => Some(fs::Permissions::from_mode(mode)),
        None => fs::metadata(target).ok().map(|meta| meta.permissions()),
    };
    match permissions {
        Some(permissions) => fs::set_permissions(temp, permissions),
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn set_permissions(temp: &Path, target: &Path, _mode: Option<u32>) -> io::Result<()> {
    match fs::metadata(target) {
        Ok(meta) => fs::set_permissions(temp, meta.permissions()),
        Err(_) => Ok(()),
    }
}

/// 在目标同目录建一个独占的临时文件；同名残留（崩溃留下的）跳过。
fn create_temp(parent: &Path, name: &str) -> io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    for attempt in 0..100 {
        let candidate = parent.join(format!(".{name}.tmp-{pid}-{attempt}"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} 的临时文件名连续 100 次冲突", parent.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::support::tempdir;

    #[test]
    fn replaces_content_without_leaving_temporaries() {
        let dir = tempdir();
        let path = dir.path().join("gugu.toml");
        fs::write(&path, "old").expect("写初稿");

        write(&path, b"new").expect("原子写");
        assert_eq!(fs::read(&path).expect("读回"), b"new");
        let leftovers: Vec<String> = fs::read_dir(dir.path())
            .expect("列目录")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "不该留下临时文件: {leftovers:?}");
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_original_mode_and_private_files_are_0600() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir();
        let path = dir.path().join("gugu.toml");
        fs::write(&path, "secret").expect("写初稿");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("设置权限");

        write(&path, b"new secret").expect("原子写");
        let mode = fs::metadata(&path).expect("元信息").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "替换后必须沿用原权限");

        let key = dir.path().join("account.key");
        write_private(&key, b"private").expect("私钥写盘");
        let mode = fs::metadata(&key).expect("元信息").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "新私钥必须只有属主可读写");
    }
}
