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
    /// 自动签发与续期。
    #[serde(default)]
    pub acme: AcmeConfig,
}

fn default_warn_days() -> i64 {
    DEFAULT_WARN_DAYS
}

impl Default for CertConfig {
    fn default() -> Self {
        Self {
            warn_days: DEFAULT_WARN_DAYS,
            entries: Vec::new(),
            acme: AcmeConfig::default(),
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

        self.acme.validate()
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

/// ACME 自动签发与续期。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcmeConfig {
    /// 是否启用自动续期。签发命令不受这一项限制。
    #[serde(default)]
    pub enabled: bool,
    /// 目录地址；默认 Let's Encrypt 生产环境。
    #[serde(default = "default_directory")]
    pub directory: String,
    /// 账户联系地址，形如 `mailto:ops@example.com`。
    #[serde(default)]
    pub contact: Option<String>,
    /// 账户凭据的落盘目录；缺省为配置目录下的 `certs/acme`。
    #[serde(default)]
    pub state_dir: Option<PathBuf>,
    /// HTTP-01 挑战文件写入的目录，该目录要能被 Web 服务器按 `/.well-known/acme-challenge/` 提供。
    #[serde(default)]
    pub webroot: Option<PathBuf>,
    /// 续期阈值：剩余天数不高于它就续期。
    #[serde(default = "default_renew_days")]
    pub renew_days: i64,
    #[serde(default)]
    pub orders: Vec<AcmeOrder>,
}

fn default_directory() -> String {
    "https://acme-v02.api.letsencrypt.org/directory".to_string()
}

fn default_renew_days() -> i64 {
    30
}

impl Default for AcmeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            directory: default_directory(),
            contact: None,
            state_dir: None,
            webroot: None,
            renew_days: default_renew_days(),
            orders: Vec::new(),
        }
    }
}

impl AcmeConfig {
    /// 校验目录地址、阈值与订单。
    ///
    /// # Errors
    /// 地址不是 HTTP(S)、阈值为零以下、订单缺域名或域名含通配符时返回原因。
    pub fn validate(&self) -> crate::error::Result<()> {
        if !self.directory.starts_with("https://") && !self.directory.starts_with("http://") {
            return Err(crate::error::GuguError::ConfigError(format!(
                "daemon.certs.acme.directory「{}」不是 HTTP(S) 地址",
                self.directory
            )));
        }
        if !(1..=3650).contains(&self.renew_days) {
            return Err(crate::error::GuguError::ConfigError(format!(
                "daemon.certs.acme.renew_days 是 {}，取值应在 1 到 3650 之间（天）",
                self.renew_days
            )));
        }
        if !self.enabled && self.orders.is_empty() {
            return Ok(());
        }

        let mut seen = HashSet::new();
        for (index, order) in self.orders.iter().enumerate() {
            let number = index + 1;
            if order.name.trim().is_empty() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.acme.orders 第 {number} 项缺少 name"
                )));
            }
            if !seen.insert(order.name.as_str()) {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.acme.orders 第 {number} 项的 name「{}」与前面的条目重复",
                    order.name
                )));
            }
            if order.domains.is_empty() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.acme.orders 第 {number} 项（{}）的 domains 为空",
                    order.name
                )));
            }
            for domain in &order.domains {
                if let Some(reason) = domain_problem(domain) {
                    return Err(crate::error::GuguError::ConfigError(format!(
                        "daemon.certs.acme.orders 第 {number} 项（{}）的域名「{domain}」{reason}",
                        order.name
                    )));
                }
            }
            if order.cert.as_os_str().is_empty() || order.key.as_os_str().is_empty() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.acme.orders 第 {number} 项（{}）需要同时写 cert 与 key",
                    order.name
                )));
            }
            if self.webroot.is_none() && order.webroot.is_none() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.certs.acme.orders 第 {number} 项（{}）没有可用的 webroot：订单级与全局都没有设置",
                    order.name
                )));
            }
        }
        Ok(())
    }
}

/// 域名只接受纯主机名：通配符要走 DNS-01，这里直接拒绝并说明。
fn domain_problem(domain: &str) -> Option<&'static str> {
    let domain = domain.trim();
    if domain.is_empty() {
        return Some("为空");
    }
    if domain.contains('*') {
        return Some("含通配符，HTTP-01 无法验证通配符，需要改用 DNS-01");
    }
    if domain.contains("://") || domain.contains('/') || domain.contains(':') {
        return Some("带协议、端口或路径，只写主机名");
    }
    if domain.chars().any(char::is_whitespace) {
        return Some("含空白");
    }
    None
}

/// ACME 的一个订单：一组域名对应一对证书与私钥。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcmeOrder {
    /// 展示名，同时用于去重。
    pub name: String,
    /// 同一张证书覆盖的域名，第一个作为主域名。
    pub domains: Vec<String>,
    /// 证书链的写入路径。
    pub cert: PathBuf,
    /// 私钥的写入路径。
    pub key: PathBuf,
    /// 覆盖全局 webroot。
    #[serde(default)]
    pub webroot: Option<PathBuf>,
}
