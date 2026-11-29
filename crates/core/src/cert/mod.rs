// 证书管理：解析证书文件、按目标巡检、给续期判断提供依据。
//
// 只读这一步不碰文件：解析、比对与结论都在内存里完成。签发与续期在 `acme` 模块，
// 写盘与重载由调用方按写开关决定。

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::path_to_forward_slashes;

mod acme;
mod config;
mod key;
mod parse;
mod renew;
mod source;
mod verdict;

pub use acme::{issue, issue_with, Issued};
pub use config::{AcmeConfig, AcmeOrder, CertConfig, CertEntry, DEFAULT_WARN_DAYS};
pub use parse::parse_chain;
pub use renew::{plan, run, store, Outcome, PlanItem};
pub use source::{collect, Sources};

/// 证书里对外展示的字段，时间统一是 UTC 秒精度的 RFC3339。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Certificate {
    pub subject: String,
    pub issuer: String,
    pub serial: String,
    pub not_before: String,
    pub not_after: String,
    /// 距失效的整天数，已过期时为负。
    pub days_left: i64,
    /// 秒级余量：临期判断按秒，展示按天。
    pub seconds_left: i64,
    pub san: Vec<String>,
    pub key_algorithm: String,
    pub key_bits: Option<usize>,
    pub signature_algorithm: String,
    pub self_signed: bool,
    pub ca: bool,
    /// SubjectPublicKeyInfo 的原始 DER，仅用于与私钥比对，不对外序列化。
    #[serde(skip)]
    pub spki: Vec<u8>,
}

/// 结论级别，与巡检报告的其他模块保持一致的三档。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warn,
    Info,
}

/// 一条结论：代码供筛选，正文给用户看。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub level: Level,
    pub code: String,
    pub message: String,
}

impl Finding {
    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Error,
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn warn(code: &str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Warn,
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn info(code: &str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Info,
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// 一个文件里解析出的证书序列，叶证书在最前。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chain {
    pub path: String,
    pub certificates: Vec<Certificate>,
    pub findings: Vec<Finding>,
}

impl Chain {
    pub fn leaf(&self) -> Option<&Certificate> {
        self.certificates.first()
    }
}

/// 巡检目标的来源：从 Web 服务配置里扫到的，还是配置里显式登记的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    /// nginx / Caddy 配置里引用的证书。
    Scan,
    /// 在 `[daemon.certs]` 里显式登记。
    Config,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Scan => "scan",
            Origin::Config => "config",
        }
    }
}

/// 一张待检的证书：证书文件必填，私钥可选，域名用于覆盖判断。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Target {
    /// 展示名：站点域名或登记项名称。
    pub name: String,
    pub cert: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<PathBuf>,
    /// 期望覆盖的域名；为空时跳过覆盖判断。
    #[serde(default)]
    pub hosts: Vec<String>,
    /// 来源说明，例如「nginx · edge-nginx」。
    pub origin: String,
    pub source: Origin,
}

/// 一个目标的巡检结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inspection {
    pub name: String,
    pub cert: String,
    pub key: Option<String>,
    pub origin: String,
    pub source: Origin,
    /// 证书链；文件读不到或解析失败时为空。
    pub chains: Vec<Chain>,
    /// 私钥与叶证书是否匹配；对不上是错误，读不出算法时留空。
    pub key_matched: Option<bool>,
    pub findings: Vec<Finding>,
    /// 只有错误级结论会让整份巡检判为不通过。
    pub ok: bool,
}

impl Inspection {
    /// 叶证书的失效时间，续期判断用。
    pub fn expires_at(&self) -> Option<DateTime<Utc>> {
        let leaf = self.chains.first()?.leaf()?;
        chrono::DateTime::parse_from_rfc3339(&leaf.not_after)
            .ok()
            .map(|at| at.with_timezone(&Utc))
    }

    /// 最短剩余秒数，用于「最紧迫的一张」排序。
    pub fn seconds_left(&self) -> Option<i64> {
        self.chains.first()?.leaf().map(|leaf| leaf.seconds_left)
    }

    pub fn has(&self, level: Level) -> bool {
        self.findings.iter().any(|finding| finding.level == level)
    }
}

/// 巡检阈值：剩余天数低于它就报临期。
pub const WARN_DAYS: i64 = 30;

/// 巡检一个目标。`now` 由调用方传入，测试里可以固定时间。
pub fn inspect(target: &Target, now: DateTime<Utc>) -> Inspection {
    let mut inspection = Inspection {
        name: target.name.clone(),
        cert: path_to_forward_slashes(&target.cert),
        key: target.key.as_deref().map(path_to_forward_slashes),
        origin: target.origin.clone(),
        source: target.source,
        chains: Vec::new(),
        key_matched: None,
        findings: Vec::new(),
        ok: false,
    };

    match std::fs::read(&target.cert) {
        Ok(bytes) => inspection
            .chains
            .push(parse_chain(&inspection.cert, &bytes, now)),
        Err(error) => inspection.findings.push(Finding::error(
            "cert.read",
            format!("读不到证书文件 {}：{error}", target.cert.display()),
        )),
    }

    for chain in &inspection.chains {
        inspection.findings.extend(chain.findings.iter().cloned());
    }

    if let Some(key) = &target.key {
        match key::check(key, inspection.chains.first()) {
            key::Check::Matched => inspection.key_matched = Some(true),
            key::Check::Mismatched => {
                inspection.key_matched = Some(false);
                inspection.findings.push(Finding::error(
                    "cert.key-mismatch",
                    format!("私钥 {} 与证书不是一对，部署后会握手失败", key.display()),
                ));
            }
            key::Check::Unreadable(reason) => inspection
                .findings
                .push(Finding::warn("cert.key-unreadable", reason)),
            key::Check::Unsupported(reason) => inspection
                .findings
                .push(Finding::info("cert.key-unchecked", reason)),
        }
    }

    verdict::judge(&mut inspection, target, now, WARN_DAYS);
    inspection.ok = !inspection.has(Level::Error);
    inspection
}

/// 读一个文件并解析，供只需要证书字段的调用方（例如站点表）使用。
pub fn read(path: &Path, now: DateTime<Utc>) -> Chain {
    let shown = path_to_forward_slashes(path);
    match std::fs::read(path) {
        Ok(bytes) => parse_chain(&shown, &bytes, now),
        Err(error) => parse::failed(&shown, format!("读不到 {shown}：{error}")),
    }
}

/// 站点域名是否被证书覆盖：精确匹配或单层通配。
pub fn covers(san: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    san.iter().any(|name| {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        if name == host {
            return true;
        }
        match name.strip_prefix("*.") {
            Some(suffix) => host.strip_suffix(suffix).is_some_and(|prefix| {
                prefix.ends_with('.') && !prefix[..prefix.len() - 1].contains('.')
            }),
            None => false,
        }
    })
}
