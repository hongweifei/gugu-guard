//! `gugu web cert`：巡检证书、签发与续期 ACME 订单。
//!
//! 巡检与签发都走服务端：证书路径的解析基准是守护进程的配置目录，
//! CLI 不自己推断文件位置，也不自己连 ACME 目录。

use anyhow::{Context, Result};
use gugu_core::cert::{Inspection, Outcome, PlanItem};
use serde::Deserialize;

use super::{get_json, ApiHelper};
use crate::CertAction;

/// 巡检响应，形状与 `GET /api/v1/certs` 对齐。
#[derive(Debug, Deserialize, serde::Serialize)]
struct CertReport {
    warn_days: i64,
    acme_enabled: bool,
    inspections: Vec<Inspection>,
    plan: Vec<PlanItem>,
    #[serde(default)]
    warnings: Vec<String>,
}

/// 签发结果，形状与 `POST /api/v1/certs/renew` 对齐。
#[derive(Debug, Deserialize, serde::Serialize)]
struct RenewReport {
    outcomes: Vec<Outcome>,
    #[serde(default)]
    reloads: Vec<Reload>,
    #[serde(default)]
    note: String,
    /// 有订单失败时服务端返回 422，并把摘要放在这里。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Deserialize, serde::Serialize)]
struct Reload {
    instance: String,
    ok: bool,
    message: String,
}

pub(super) async fn dispatch(api: &ApiHelper<'_>, action: &CertAction) -> Result<()> {
    match action {
        CertAction::List { json } => {
            let report: CertReport = get_json(api, "/api/v1/certs").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(());
            }
            super::output::print_cert_inspections(
                &report.inspections,
                report.warn_days,
                report.acme_enabled,
            );
            if !super::output::print_cert_plan(&report.plan)
                && !report.inspections.is_empty()
                && !report.acme_enabled
            {
                println!("没有 ACME 订单：在 daemon.certs.acme.orders 里登记域名后即可签发");
            }
            for warning in &report.warnings {
                eprintln!("采集告警: {warning}");
            }
        }

        CertAction::Renew { name, json } => {
            let body = match name {
                Some(name) => serde_json::json!({ "name": name }),
                None => serde_json::json!({}),
            };
            let resp = api
                .post("/api/v1/certs/renew")
                .json(&body)
                .send()
                .await
                .context("无法连接到守护进程")?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            // 订单失败时服务端给 422，正文仍带逐条结果，所以先解析再看状态。
            let report: RenewReport = match serde_json::from_str(&text) {
                Ok(report) => report,
                Err(_) if !status.is_success() => {
                    anyhow::bail!("请求失败 ({status}): {}", text.trim())
                }
                Err(error) => return Err(error).context("解析签发结果失败"),
            };
            if *json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                let reloads: Vec<(String, bool, String)> = report
                    .reloads
                    .iter()
                    .map(|item| (item.instance.clone(), item.ok, item.message.clone()))
                    .collect();
                super::output::print_cert_renew(&report.outcomes, &reloads, &report.note);
            }
            if let Some(error) = report.error {
                anyhow::bail!("{error}");
            }
        }
    }
    Ok(())
}
