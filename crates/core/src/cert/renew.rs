//! 续期：按阈值挑出要续的订单，签发后原子替换证书与私钥。
//!
//! 续期只处理 `daemon.certs.acme.orders` 里的条目；扫描到的证书由外部工具管理。

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::path_to_forward_slashes;

use super::acme::{self, Issued};
use super::config::{AcmeConfig, AcmeOrder};

/// 一个订单的续期判断。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanItem {
    pub name: String,
    pub domains: Vec<String>,
    pub cert: String,
    pub due: bool,
    /// 现有证书的剩余天数；没有证书或读不出来时为空。
    pub days_left: Option<i64>,
    pub reason: String,
}

/// 一次续期的结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub name: String,
    pub ok: bool,
    pub message: String,
    /// 签发后的剩余天数，用于确认新证书已经生效。
    pub days_left: Option<i64>,
}

/// 按到期时间排出续期计划。
#[must_use]
pub fn plan(settings: &AcmeConfig, now: DateTime<Utc>) -> Vec<PlanItem> {
    settings
        .orders
        .iter()
        .map(|order| {
            let (days_left, reason, due) = inspect(order, settings.renew_days, now);
            PlanItem {
                name: order.name.clone(),
                domains: order.domains.clone(),
                cert: path_to_forward_slashes(&order.cert),
                due,
                days_left,
                reason,
            }
        })
        .collect()
}

/// 判断单个订单：没有证书、读不出来或进入阈值都算到期。
fn inspect(order: &AcmeOrder, renew_days: i64, now: DateTime<Utc>) -> (Option<i64>, String, bool) {
    if !order.cert.is_file() {
        return (None, "证书还没有签发".to_string(), true);
    }
    let chain = super::read(&order.cert, now);
    let Some(leaf) = chain.leaf() else {
        let reason = chain
            .findings
            .first()
            .map(|finding| finding.message.clone())
            .unwrap_or_else(|| "现有证书无法解析".to_string());
        return (None, format!("现有证书需要重签：{reason}"), true);
    };

    let days = leaf.days_left;
    if leaf.seconds_left <= 0 {
        return (Some(days), "证书已过期，立即续期".to_string(), true);
    }
    if leaf.seconds_left <= renew_days * 86_400 {
        return (
            Some(days),
            format!("剩余 {days} 天，进入续期窗口（阈值 {renew_days} 天）"),
            true,
        );
    }
    (Some(days), format!("剩余 {days} 天，未到续期窗口"), false)
}

/// 执行续期。`only` 指定订单名时强制执行该订单，忽略阈值。
///
/// # Errors
/// 任一订单失败不会中断其余订单，失败原因逐条返回。
pub async fn run(
    settings: &AcmeConfig,
    state_dir: &Path,
    now: DateTime<Utc>,
    only: Option<&str>,
) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    for item in plan(settings, now) {
        let forced = only == Some(item.name.as_str());
        if only.is_some() && !forced {
            continue;
        }
        if !item.due && !forced {
            continue;
        }

        let Some(order) = settings.orders.iter().find(|order| order.name == item.name) else {
            continue;
        };
        outcomes.push(renew_one(settings, order, state_dir, now).await);
    }
    outcomes
}

async fn renew_one(
    settings: &AcmeConfig,
    order: &AcmeOrder,
    state_dir: &Path,
    now: DateTime<Utc>,
) -> Outcome {
    let issued = match acme::issue(settings, order, state_dir).await {
        Ok(issued) => issued,
        Err(message) => {
            return Outcome {
                name: order.name.clone(),
                ok: false,
                message,
                days_left: None,
            };
        }
    };

    let mut message = String::new();
    if let Err(error) = store(order, &issued) {
        return Outcome {
            name: order.name.clone(),
            ok: false,
            message: error,
            days_left: None,
        };
    }
    if !issued.leftovers.is_empty() {
        message = format!("挑战文件未清理：{}", issued.leftovers.join("；"));
    }

    let days_left = super::read(&order.cert, now)
        .leaf()
        .map(|leaf| leaf.days_left);
    Outcome {
        name: order.name.clone(),
        ok: true,
        message: if message.is_empty() {
            "签发完成".to_string()
        } else {
            format!("签发完成；{message}")
        },
        days_left,
    }
}

/// 把签发结果写到订单指定的路径：先备份旧文件，再原子替换。
///
/// 两张文件不能作为一个事务原子替换；因此私钥先落盘，证书失败时把私钥恢复成
/// 旧内容（首次签发则删掉新私钥），避免留下「新私钥 + 旧证书」这种无法握手的组合。
pub fn store(order: &AcmeOrder, issued: &Issued) -> Result<(), String> {
    let key_existed = order.key.exists();
    replace(&order.key, issued.key_pem.as_bytes(), true)
        .map_err(|error| format!("写入私钥失败：{error}"))?;
    if let Err(error) = replace(&order.cert, issued.cert_pem.as_bytes(), false) {
        let restored = if key_existed {
            restore_from_backup(&order.key)
        } else {
            std::fs::remove_file(&order.key).is_ok()
        };
        return Err(if restored {
            format!("写入证书失败：{error}；已恢复原私钥")
        } else {
            format!("写入证书失败：{error}；私钥与证书可能不匹配，请手工核对")
        });
    }
    Ok(())
}

/// 用 `replace` 留下的 `.gugu-bak` 恢复文件内容与权限。
fn restore_from_backup(path: &Path) -> bool {
    let backup = sibling(path, "gugu-bak");
    let Ok(original) = std::fs::read(&backup) else {
        return false;
    };
    crate::atomic::replace_preserving(path, &original).is_ok()
}

fn replace(path: &Path, content: &[u8], private: bool) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("创建目录 {} 失败：{error}", parent.display()))?;

    if path.exists() {
        let backup = sibling(path, "gugu-bak");
        std::fs::copy(path, &backup)
            .map_err(|error| format!("备份 {} 失败：{error}", backup.display()))?;
        // 备份的是同一份敏感内容：私钥备份不能比原文件更宽松。
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&backup, meta.permissions());
        }
    }

    let written = if private {
        crate::atomic::write_private(path, content)
    } else {
        crate::atomic::write(path, content)
    };
    written.map_err(|error| format!("替换 {} 失败：{error}", path.display()))
}

/// 同目录的旁路文件名：`fullchain.pem` → `fullchain.pem.gugu-bak`。
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    match path.file_name() {
        Some(name) => {
            let mut name = name.to_os_string();
            name.push(".");
            name.push(suffix);
            path.with_file_name(name)
        }
        None => path.with_extension(suffix),
    }
}
