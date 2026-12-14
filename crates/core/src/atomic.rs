//! 原子写文件：同目录临时文件写完并落盘后改名替换。
//!
//! 配置、审计与退出日志都在原有内容上整篇重写。直接 `fs::write` 先截断再写，
//! 中途失败（磁盘满、进程被杀、断电）会留下半个文件，下次启动读到的就是坏配置或
//! 只剩一半的审计记录。临时文件与目标同目录，改名因此是同一文件系统内的原子替换。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// 临时文件要继承的元信息。
#[derive(Clone, Copy, Default)]
struct Policy {
    /// 显式权限位；None 表示沿用目标现有权限。
    mode: Option<u32>,
    /// 是否把临时文件的属主/属组改成目标文件的（Unix）。
    preserve_owner: bool,
}

/// 把 `content` 完整写进 `path`，成功时目标要么是旧内容、要么是新内容。
///
/// 目标已存在时沿用它的权限位：配置文件常以 0600 保存 API Key，替换后掉成
/// 默认权限会把密钥暴露给同机其他用户。
pub(crate) fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(path, content, Policy::default())
}

/// 同 [`write`]，但新文件以 `0600` 落盘（Unix）；用于私钥与账户凭据这类新文件。
#[cfg(unix)]
pub(crate) fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(
        path,
        content,
        Policy {
            mode: Some(0o600),
            preserve_owner: false,
        },
    )
}

#[cfg(not(unix))]
pub(crate) fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(path, content, Policy::default())
}

/// 替换已有文件并保留属主、属组与权限位。
///
/// Web 服务器与数据库的配置文件常常属于各自的运行账户（如 `www-data`、`postgres`）。
/// 用守护进程自己的身份新建再改名会让文件换主，服务随后可能拒绝读取。Unix 上在
/// 临时文件句柄上 `fchown` 到原属主再改名；Windows 没有等价的「保持属主」语义，
/// ACL 由父目录继承决定，因此只保留权限位（只读标记），属主是守护进程账户。
///
/// # Errors
/// 目标不存在、无法读取原元信息、写入失败、`fchown` 失败或改名失败时返回错误；
/// 失败时临时文件会被清理，目标保持原样。
pub(crate) fn replace_preserving(path: &Path, content: &[u8]) -> io::Result<()> {
    write_impl(
        path,
        content,
        Policy {
            mode: None,
            preserve_owner: true,
        },
    )
}

fn write_impl(path: &Path, content: &[u8], policy: Policy) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let original = fs::metadata(path).ok();
    if policy.preserve_owner && original.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} 不存在，无法沿用它的属主", path.display()),
        ));
    }

    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let (temp, mut file) = create_temp(parent, &name)?;

    let written = (|| -> io::Result<()> {
        file.write_all(content)?;
        if policy.preserve_owner {
            preserve_owner(&file, original.as_ref())?;
        }
        apply_permissions(&temp, original.as_ref(), policy.mode)?;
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

/// 把临时文件的属主、属组改成原文件的。
#[cfg(unix)]
fn preserve_owner(file: &fs::File, original: Option<&fs::Metadata>) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;

    let Some(original) = original else {
        return Ok(());
    };
    // SAFETY: fd 属于仍然存活的临时文件；fchown 只修改这个文件的属主信息。
    let result = unsafe { libc::fchown(file.as_raw_fd(), original.uid(), original.gid()) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn preserve_owner(_file: &fs::File, _original: Option<&fs::Metadata>) -> io::Result<()> {
    // Windows 上没有「沿用原属主」的直接能力：新文件归守护进程账户，
    // ACL 由父目录继承；这里只保留权限位（见 apply_permissions）。
    Ok(())
}

/// 临时文件的权限：显式指定的最优先，否则沿用目标的现有权限。
fn apply_permissions(
    temp: &Path,
    original: Option<&fs::Metadata>,
    mode: Option<u32>,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let permissions = match mode {
            Some(mode) => Some(fs::Permissions::from_mode(mode)),
            None => original.map(fs::Metadata::permissions),
        };
        match permissions {
            Some(permissions) => fs::set_permissions(temp, permissions),
            None => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        match original {
            Some(meta) => fs::set_permissions(temp, meta.permissions()),
            None => Ok(()),
        }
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

    #[cfg(unix)]
    #[test]
    fn replace_preserving_keeps_mode_and_owner() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = tempdir();
        let path = dir.path().join("nginx.conf");
        fs::write(&path, "old").expect("写初稿");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("设置权限");
        let before = fs::metadata(&path).expect("元信息");

        replace_preserving(&path, b"new").expect("保留元信息替换");
        assert_eq!(fs::read(&path).expect("读回"), b"new");
        let after = fs::metadata(&path).expect("元信息");
        assert_eq!(after.mode() & 0o777, 0o640, "权限位必须保留");
        assert_eq!(after.uid(), before.uid(), "属主必须保留");
        assert_eq!(after.gid(), before.gid(), "属组必须保留");
    }
}
