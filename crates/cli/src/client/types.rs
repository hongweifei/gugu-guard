//! 响应体契约：CLI 直接反序列化的服务端响应形状。
//!
//! 只声明 CLI 会打印的字段，字段名与服务端一致；拼错会在反序列化时报错，
//! 而不是静默变成 0。展示函数在 [`super::output`]。

use gugu_core::audit::AuditEntry;
use gugu_core::history::{ExitEvent, ExitStats, MetricPoint, TrafficPoint};
use serde::{Deserialize, Serialize};

/// `GET /api/v1/nodes` 的响应体。
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct NodesResponse {
    #[serde(default)]
    pub local_name: String,
    #[serde(default)]
    pub nodes: Vec<NodeRow>,
}

/// 节点表里的一行，字段与 `NodeView` 对齐。
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct NodeRow {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub processes: usize,
    #[serde(default)]
    pub running: usize,
    #[serde(default)]
    pub last_error: Option<String>,
}

/// 历史接口的响应体：只声明 CLI 需要打印的字段。
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct HistoryResponse {
    #[serde(default)]
    pub points: Vec<MetricPoint>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct ExitsResponse {
    #[serde(default)]
    pub events: Vec<ExitEvent>,
    pub stats: ExitStats,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct SystemResponse {
    #[serde(default)]
    pub latest: Option<TrafficPoint>,
    #[serde(default)]
    pub points: Vec<TrafficPoint>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct AuditResponse {
    #[serde(default)]
    pub entries: Vec<AuditEntry>,
    #[serde(default)]
    pub retention_days: i64,
}

/// `GET /api/v1/update` 的响应：只声明 CLI 会用到的字段。
#[derive(Debug, Deserialize)]
pub(crate) struct UpdateSnapshot {
    pub current: String,
    pub platform: String,
    pub phase: String,
    pub available: bool,
    pub can_apply: bool,
    pub message: Option<String>,
    pub error: Option<String>,
    pub checked_at: Option<String>,
    pub latest: Option<UpdateRelease>,
    pub config: UpdateSettings,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateRelease {
    pub version: String,
    pub notes: Option<String>,
    pub page_url: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateSettings {
    pub auto: String,
    pub check_hours: u64,
    pub provider: String,
    pub repo: String,
}
