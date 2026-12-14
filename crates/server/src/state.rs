use std::path::PathBuf;
use std::sync::Arc;

use gugu_core::audit::AuditStore;
use gugu_core::cert::CertConfig;
use gugu_core::config::{AgentConfig, AppConfig, NodeConfig};
use gugu_core::dbstack::{DbStack, DbStackConfig};
use gugu_core::fs::Scope;
use gugu_core::manager::SharedManager;
use gugu_core::update::UpdateService;
use gugu_core::webstack::{WebStack, WebStackConfig};
use tokio::sync::mpsc;

use crate::agent::{AgentRuntime, TerminalTable};
use crate::metrics::Metrics;
use crate::nodes::NodeRegistry;
use crate::uploads::Uploads;

/// 进程没有绑定配置文件时的统一说法：配置读、写、校验三个端点共用。
pub const NO_CONFIG: &str = "当前进程没有绑定配置文件，请在命令行指定 -c";

/// 证书巡检与签发的运行期配置：阈值、登记项、ACME 与账户状态目录。
#[derive(Clone)]
pub struct CertRuntime {
    pub settings: CertConfig,
    /// 账户凭据的落盘目录，已按配置目录解析成绝对路径。
    pub state_dir: PathBuf,
}

impl CertRuntime {
    fn empty() -> Self {
        Self {
            settings: CertConfig::default(),
            state_dir: PathBuf::from("certs").join("acme"),
        }
    }
}

/// Web 服务的全部运行时状态：启动参数在这里一次成型，处理函数只读。
#[derive(Clone)]
pub struct AppState {
    pub manager: SharedManager,
    pub metrics: Arc<Metrics>,
    pub audit: Arc<AuditStore>,
    /// 节点表：本机身份 + 从节点与探测结果。
    pub nodes: Arc<NodeRegistry>,
    pub api_key: Option<String>,
    pub cors_origins: Vec<String>,
    /// 是否开放 WebUI 内置终端。
    pub terminal_enabled: bool,
    /// 终端会话的工作目录（通常为配置文件所在目录）。
    pub terminal_cwd: Option<PathBuf>,
    /// 文件管理的作用域：允许的根目录与写权限。
    pub fs: Scope,
    /// 分片上传的会话表；进程重启后未完成的上传作废。
    pub uploads: Arc<Uploads>,
    /// `POST /api/v1/shutdown` 用以请求守护进程优雅停止；
    /// 由 CLI 的 run_core 注入，测试或不接 API 的形态下为 None。
    pub shutdown_tx: Option<mpsc::Sender<()>>,
    /// `POST /api/v1/restart` 用以请求「优雅停止后重新拉起」；
    /// 同样由 run_core 注入，未接线时重启接口返回未启用。
    pub restart_tx: Option<mpsc::Sender<()>>,
    /// 自更新服务；不接时更新接口返回未启用。
    pub updates: Option<Arc<UpdateService>>,
    /// 纳管的 nginx / OpenResty / Caddy 实例。
    pub webstack: Arc<WebStack>,
    /// 纳管的数据库实例：巡检、查询、备份与配置。
    pub dbstack: Arc<DbStack>,
    /// 证书巡检与 ACME 续期。
    pub certs: Arc<CertRuntime>,
    /// 基于 ACP 的外部 agent：会话表、权限与连接驱动。
    pub agent: Arc<AgentRuntime>,
    /// agent 在节点上执行命令时的终端表；从节点端点也用它。
    pub agent_terminals: Arc<TerminalTable>,
    /// 配置文件路径；进程未绑定配置文件时为 None。
    pub config_path: Option<PathBuf>,
    /// 启动时的声明态配置，设置页据此判断哪些改动要重启才生效。
    pub boot_config: Arc<AppConfig>,
}

impl AppState {
    /// 最小可用状态：只有本机节点表、内存审计、无认证、无跨域限制。
    pub fn new(manager: SharedManager) -> Self {
        let agent_terminals = Arc::new(TerminalTable::new(AgentConfig::default().output_limit));
        Self {
            manager,
            metrics: Arc::new(Metrics::new()),
            audit: Arc::new(AuditStore::disabled()),
            nodes: Arc::new(NodeRegistry::local_only()),
            api_key: None,
            cors_origins: Vec::new(),
            terminal_enabled: false,
            terminal_cwd: None,
            fs: Scope::default(),
            uploads: Arc::new(Uploads::default()),
            shutdown_tx: None,
            restart_tx: None,
            updates: None,
            webstack: Arc::new(WebStack::new(&WebStackConfig::default())),
            dbstack: Arc::new(DbStack::new(&DbStackConfig::default())),
            certs: Arc::new(CertRuntime::empty()),
            agent: Arc::new(AgentRuntime::new(
                AgentConfig::default(),
                Scope::default(),
                Arc::clone(&agent_terminals),
                Arc::new(AuditStore::disabled()),
                Arc::new(NodeRegistry::local_only()),
            )),
            agent_terminals,
            config_path: None,
            boot_config: Arc::new(AppConfig::default()),
        }
    }

    /// 设置 API Key；None 表示不认证。
    #[must_use]
    pub fn with_api_key(mut self, api_key: Option<String>) -> Self {
        self.api_key = api_key;
        self
    }

    /// 设置跨域白名单；空表示允许任意来源。
    #[must_use]
    pub fn with_cors_origins(mut self, origins: Vec<String>) -> Self {
        self.cors_origins = origins;
        self
    }

    /// 按配置构建节点表；配置有误时返回拼好的问题清单，不进入运行态。
    ///
    /// # Errors
    /// 节点重名、地址不合法、对外地址缺 Key 时返回原因。
    pub fn with_nodes(
        mut self,
        configs: &[NodeConfig],
        node_name: Option<String>,
    ) -> Result<Self, String> {
        let problems = gugu_core::config::validate_nodes(configs);
        if !problems.is_empty() {
            return Err(problems.join("；"));
        }
        self.nodes = Arc::new(NodeRegistry::new(configs, node_name));
        Ok(self)
    }

    /// 直接注入已构建的节点表，用于测试与自定义探测配置。
    #[must_use]
    pub fn with_registry(mut self, nodes: Arc<NodeRegistry>) -> Self {
        self.nodes = nodes;
        self
    }

    /// 注入审计仓库；不接时审计只留内存。
    #[must_use]
    pub fn with_audit(mut self, audit: Arc<AuditStore>) -> Self {
        self.audit = audit;
        self
    }

    /// 按目录构建落盘审计；None 时审计只留内存。
    #[must_use]
    pub fn with_audit_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.audit = Arc::new(dir.map_or_else(AuditStore::disabled, AuditStore::new));
        self
    }

    /// 注入终端开关与工作目录；不调用时终端关闭。
    #[must_use]
    pub fn with_terminal(mut self, enabled: bool, cwd: Option<PathBuf>) -> Self {
        self.terminal_enabled = enabled;
        self.terminal_cwd = cwd;
        self
    }

    /// 注入文件管理的作用域：根目录白名单与写权限。
    #[must_use]
    pub fn with_fs(mut self, roots: Vec<PathBuf>, writable: bool) -> Self {
        self.fs = Scope::new(roots, writable);
        self
    }

    /// 注入单次上传的累计总量上限，单位字节；0 表示不限制。
    #[must_use]
    pub fn with_upload_limit(mut self, bytes: u64) -> Self {
        self.uploads = Arc::new(Uploads::new(bytes));
        self
    }

    /// 注入守护进程停止信号的发送端。
    #[must_use]
    pub fn with_shutdown(mut self, shutdown_tx: Option<mpsc::Sender<()>>) -> Self {
        self.shutdown_tx = shutdown_tx;
        self
    }

    /// 注入守护进程重启信号的发送端；不接时重启接口返回未启用。
    #[must_use]
    pub fn with_restart(mut self, restart_tx: Option<mpsc::Sender<()>>) -> Self {
        self.restart_tx = restart_tx;
        self
    }

    /// 注入自更新服务；不调用时更新接口不可用。
    #[must_use]
    pub fn with_updates(mut self, updates: Option<Arc<UpdateService>>) -> Self {
        self.updates = updates;
        self
    }

    /// 按配置构建 Web 服务器实例表；实例问题只记录，不阻止启动。
    #[must_use]
    pub fn with_webstack(mut self, settings: &WebStackConfig) -> Self {
        self.webstack = Arc::new(WebStack::new(settings));
        self
    }

    /// 按配置构建数据库实例表；实例问题只记录，不阻止启动。
    #[must_use]
    pub fn with_dbstack(mut self, settings: &DbStackConfig) -> Self {
        self.dbstack = Arc::new(DbStack::new(settings));
        self
    }

    /// 注入证书配置与账户状态目录。写权限仍由 `daemon.webstack.write` 决定。
    #[must_use]
    pub fn with_certs(mut self, settings: CertConfig, state_dir: PathBuf) -> Self {
        self.certs = Arc::new(CertRuntime {
            settings,
            state_dir,
        });
        self
    }

    /// 注入配置文件路径与启动时的声明态配置。
    ///
    /// 设置在启动时一次性构建的能力（监听、认证、文件作用域、各子系统）无法热改，
    /// 设置页用这份快照算出「保存后仍需重启」的段。
    #[must_use]
    pub fn with_config(mut self, path: Option<PathBuf>, settings: &AppConfig) -> Self {
        self.config_path = path;
        self.boot_config = Arc::new(settings.clone());
        self
    }

    /// 注入 agent 配置与会话目录。
    ///
    /// 文件作用域、审计与节点表从当前状态取，因此要在 [`AppState::with_fs`]、
    /// [`AppState::with_audit`]、[`AppState::with_nodes`] 之后调用。
    #[must_use]
    pub fn with_agent(mut self, settings: AgentConfig) -> Self {
        self.agent_terminals = Arc::new(TerminalTable::new(settings.output_limit));
        self.agent = Arc::new(AgentRuntime::new(
            settings,
            self.fs.clone(),
            Arc::clone(&self.agent_terminals),
            Arc::clone(&self.audit),
            Arc::clone(&self.nodes),
        ));
        self
    }

    /// 设置页能否保存配置。
    ///
    /// 与终端、文件写这些开关不同，这一项不参与启动门槛：默认部署监听 `0.0.0.0`
    /// 又没配 Key，直接拒绝启动会把既有部署拦在门外。这里退一步，把面板转为只读，
    /// 并把原因交给前端说明。
    #[must_use]
    pub fn config_writable(&self) -> bool {
        self.config_blocked().is_none()
    }

    /// 设置页只读的原因；可写时为空。
    ///
    /// 门槛依次是：绑定了配置文件、`daemon.web.config_write` 打开、
    /// 面板不是「对外监听且没有 API Key」的裸奔状态。后两条由
    /// [`gugu_core::config::WebConfig::config_blocked`] 判定，`gugu check` 用的是同一份。
    #[must_use]
    pub fn config_blocked(&self) -> Option<String> {
        if self.config_path.is_none() {
            return Some(NO_CONFIG.to_string());
        }
        self.boot_config
            .daemon
            .web
            .config_blocked(self.api_key.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, url: &str, key: Option<&str>) -> NodeConfig {
        NodeConfig {
            name: name.to_string(),
            label: None,
            url: url.to_string(),
            api_key: key.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn with_nodes_rejects_a_duplicated_name() {
        let configs = [
            node("web1", "http://127.0.0.1:9091", None),
            node("web1", "http://127.0.0.1:9092", None),
        ];
        let err = AppState::new(gugu_core::manager::start(&AppConfig::default(), None))
            .with_nodes(&configs, None)
            .err()
            .expect("重名应被拒绝");
        assert!(err.contains("web1"), "问题清单应点名冲突的节点: {err}");
    }

    #[tokio::test]
    async fn with_nodes_builds_a_normalized_registry() {
        let mut config = node("web1", "  http://127.0.0.1:9091/  ", Some("  "));
        config.label = Some("   ".to_string());
        let state = AppState::new(gugu_core::manager::start(&AppConfig::default(), None))
            .with_nodes(&[config], Some("中心机".to_string()))
            .expect("配置有效");
        assert_eq!(state.nodes.local_name(), "中心机");
        let remote = state.nodes.remote("web1").expect("web1 应在表里");
        assert_eq!(remote.base(), "http://127.0.0.1:9091");
        // 空白标签与空白 Key 在构造时丢弃
        assert_eq!(remote.display_name(), "web1");
        assert_eq!(remote.api_key(), None);
    }
}
