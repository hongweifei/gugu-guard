//! `[daemon.certs]` 配置段：巡检阈值与显式登记的证书。

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 剩余天数低于这个值报临期。
pub const DEFAULT_WARN_DAYS: i64 = 30;

/// 证书管理的配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CertConfig {
    /// 临期阈值：剩余天数小于等于它就提示续期。
    #[serde(default = "default_warn_days")]
    pub warn_days: i64,
    /// 显式登记的证书。Web 服务配置里扫到的证书不需要写在这里。
    #[serde(default)]
    pub entries: Vec<CertEntry>,
}

fn default_warn_days() -> i64 {
    DEFAULT_WARN_DAYS
}

impl Default for CertConfig {
    fn default() -> Self {
        Self {
            warn_days: DEFAULT_WARN_DAYS,
            entries: Vec::new(),
        }
    }
}

impl CertConfig {
    /// 校验登记项：名称唯一、路径非空，阈值落在一年以内。
    ///
    /// # Errors
    /// 任一条件不满足时返回 `GuguError::ConfigError`，正文点名第几项。
    pub fn validate(&self) -> crate::error::Result<()> {
        if !(1..=3650).contains(&self.warn_days) {
            return Err(crate::error::GuguError::ConfigError(format!(
                "daemon.certs.warn_days 是 {}，取值应在 1 到 3650 之间（天）",
                self.warn_days
            )));
        }

        let mut seen = HashSet::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let number = index + 1;
            if entry.name.trim().is_empty() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.entries 第 {number} 项缺少 name"
                )));
            }
            if entry.cert.as_os_str().to_string_lossy().trim().is_empty() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.entries 第 {number} 项（{}）缺少 cert",
                    entry.name
                )));
            }
            if entry
                .key
                .as_ref()
                .is_some_and(|path| path.as_os_str().to_string_lossy().trim().is_empty())
            {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.entries 第 {number} 项（{}）的 key 是空字符串，不需要私钥就删掉这一行",
                    entry.name
                )));
            }
            if !seen.insert(entry.name.as_str()) {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.entries 第 {number} 项的 name「{}」与前面的条目重复",
                    entry.name
                )));
            }
        }
        Ok(())
    }
}

/// 配置里登记的一张证书。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CertEntry {
    /// 展示名，同时用于去重。
    pub name: String,
    /// 证书文件；PEM 链可以写多张。
    pub cert: PathBuf,
    /// 私钥文件，用于核对配对。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<PathBuf>,
    /// 期望覆盖的域名；为空时跳过覆盖判断。
    #[serde(default)]
    pub hosts: Vec<String>,
}
