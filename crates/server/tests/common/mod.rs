//! 集成测试共用的临时目录。
//!
//! 不引入 `tempfile` 依赖：它会把 getrandom 等一串传递依赖带进依赖树。
//! 返回的是真实路径：Windows 的系统临时目录可能带 8.3 短名（如 `RUNNER~1`），
//! 断言里的期望值与接口返回的规范化结果必须落在同一种写法上。

#![allow(dead_code, clippy::new_without_default)]

use std::path::{Path, PathBuf};

use gugu_core::config::canonicalize_clean;

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// 在系统临时目录下创建唯一目录（进程号 + 纳秒 + 序号），Drop 时递归删除。
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "gugu-server-test-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("创建测试临时目录失败");
        Self {
            path: canonicalize_clean(&path),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn tempdir() -> TempDir {
    TempDir::new()
}
