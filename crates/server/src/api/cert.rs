//! 证书接口：巡检汇总与续期触发。
//!
//! 巡检是只读的，扫描 Web 服务配置里引用的证书并叠加配置登记项；续期只处理
//! `daemon.certs.acme.orders` 里的订单，成功后按 `daemon.webstack.write` 决定是否重载。

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use gugu_core::cert::{self, Inspection, Outcome, PlanItem};
use gugu_core::error::GuguError;
use gugu_core::webstack::WebStack;
use serde::{Deserialize, Serialize};

use super::failure;
use crate::state::{AppState, CertRuntime};

/// 自动续期的检查间隔。
const CHECK_INTERVAL: Duration = Duration::from_secs(3600);

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/certs", get(list_certs))
        .route("/api/v1/certs/renew", post(renew_certs))
}

/// 巡检汇总：全部目标、续期计划与统计。
#[derive(Debug, Serialize)]
struct CertReport {
    warn_days: i64,
    acme_enabled: bool,
    write: bool,
    total: usize,
    ok: usize,
    failing: usize,
    expiring: usize,
    warnings: Vec<String>,
    inspections: Vec<Inspection>,
    plan: Vec<PlanItem>,
}

#[derive(Debug, Deserialize)]
struct RenewBody {
    /// 只续期或强制签发这一个订单；留空时只处理已到期的订单。
    #[serde(default)]
    name: Option<String>,
}

/// 重载结果按实例列出。
#[derive(Debug, Serialize)]
struct ReloadNote {
    instance: String,
    ok: bool,
    message: String,
}

#[derive(Debug, Serialize)]
struct RenewReport {
    outcomes: Vec<Outcome>,
    reloads: Vec<ReloadNote>,
    /// 给调用方的补充说明：为什么没有重载，或重载后仍然失败。
    note: String,
    /// 有订单失败时的摘要；全成功时为 None。
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

async fn list_certs(State(state): State<AppState>) -> Response {
    let webstack = Arc::clone(&state.webstack);
    let runtime = Arc::clone(&state.certs);
    let job = tokio::task::spawn_blocking(move || report(&webstack, &runtime));
    match job.await {
        Ok(report) => Json(report).into_response(),
        Err(error) => failure(GuguError::WebFailed(format!("证书巡检被中断: {error}"))),
    }
}

fn report(webstack: &WebStack, runtime: &CertRuntime) -> CertReport {
    let now = Utc::now();
    let sources = cert::collect(webstack, &runtime.settings);
    let inspections: Vec<Inspection> = sources
        .targets
        .iter()
        .map(|target| cert::inspect(target, now))
        .collect();
    let plan = cert::plan(&runtime.settings.acme, now);

    let ok = inspections.iter().filter(|item| item.ok).count();
    let expiring = inspections
        .iter()
        .filter(|item| {
            item.findings
                .iter()
                .any(|finding| finding.code == "cert.expiring")
        })
        .count();

    CertReport {
        warn_days: runtime.settings.warn_days,
        acme_enabled: runtime.settings.acme.enabled,
        write: webstack.write(),
        total: inspections.len(),
        ok,
        failing: inspections.len() - ok,
        expiring,
        warnings: sources.warnings,
        inspections,
        plan,
    }
}

async fn renew_certs(State(state): State<AppState>, Json(body): Json<RenewBody>) -> Response {
    let settings = &state.certs.settings.acme;
    if let Some(name) = body.name.as_deref() {
        if !settings.orders.iter().any(|order| order.name == name) {
            return failure(GuguError::NotFound(format!(
                "daemon.certs.acme.orders 里没有名为 {name} 的订单"
            )));
        }
    } else if !settings.enabled {
        return failure(GuguError::ConfigInvalid(
            "自动续期未启用（daemon.certs.acme.enabled）；指定订单名可以单独签发".to_string(),
        ));
    }

    let runtime = Arc::clone(&state.certs);
    let name = body.name.clone();
    let outcomes = cert::run(
        &runtime.settings.acme,
        &runtime.state_dir,
        Utc::now(),
        name.as_deref(),
    )
    .await;

    let succeeded = outcomes.iter().any(|item| item.ok);
    let mut note = String::new();
    let reloads = if succeeded {
        reload_all(&state).await
    } else {
        Vec::new()
    };
    if succeeded {
        note = if state.webstack.write() {
            "证书已更新并已重载 Web 服务".to_string()
        } else {
            "证书已更新；daemon.webstack.write 未开启，请在 Web 服务视图手动重载".to_string()
        };
        if reloads.iter().any(|item| !item.ok) {
            note.push_str("；有实例重载失败，详见 reloads");
        }
    }

    // 有订单失败就给失败状态码：审计据此记下结果，调用方也能按退出码判断。
    let failed: Vec<&Outcome> = outcomes.iter().filter(|item| !item.ok).collect();
    let error = (!failed.is_empty()).then(|| {
        failed
            .iter()
            .map(|item| format!("{}：{}", item.name, item.message))
            .collect::<Vec<_>>()
            .join("；")
    });
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };

    (
        status,
        Json(RenewReport {
            outcomes,
            reloads,
            note,
            error,
        }),
    )
        .into_response()
}

/// 逐个重载已登记的实例；写开关关闭时不做任何事。
async fn reload_all(state: &AppState) -> Vec<ReloadNote> {
    let webstack = Arc::clone(&state.webstack);
    if !webstack.write() {
        return Vec::new();
    }
    let job = tokio::task::spawn_blocking(move || {
        webstack
            .entries()
            .iter()
            .map(|instance| match webstack.reload(&instance.name) {
                Ok(report) => ReloadNote {
                    instance: instance.name.clone(),
                    ok: report.ok,
                    message: report.output,
                },
                Err(error) => ReloadNote {
                    instance: instance.name.clone(),
                    ok: false,
                    message: error.to_string(),
                },
            })
            .collect::<Vec<_>>()
    });
    job.await.unwrap_or_default()
}

/// 起一个后台任务按小时检查续期；自动续期关闭时任务只做空转。
pub(crate) fn spawn_auto(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(CHECK_INTERVAL);
        loop {
            ticker.tick().await;
            if !state.certs.settings.acme.enabled {
                continue;
            }
            let runtime = Arc::clone(&state.certs);
            let outcomes =
                cert::run(&runtime.settings.acme, &runtime.state_dir, Utc::now(), None).await;
            for outcome in &outcomes {
                if outcome.ok {
                    tracing::info!("证书续期完成: {}（{}）", outcome.name, outcome.message);
                } else {
                    tracing::error!("证书续期失败: {}  {}", outcome.name, outcome.message);
                }
            }
            if outcomes.iter().any(|item| item.ok) {
                for note in reload_all(&state).await {
                    if !note.ok {
                        tracing::warn!("重载 {} 失败: {}", note.instance, note.message);
                    }
                }
            }
        }
    })
}
