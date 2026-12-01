//! 守护进程与 Web 服务的配置模型。

use serde::{Deserialize, Serialize};

use crate::config::{UpdateConfig, DEFAULT_BIND_ADDR, DEFAULT_PORT};

/// webhook 载荷格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WebhookFormat {
    /// 钉钉 / 企业微信自定义机器人：`{"msgtype":"text","text":{"content": …}}`
    #[default]
    Dingtalk,
    /// 飞书自定义机器人：`{"msg_type":"text","content":{"text": …}}`
    Feishu,
    /// 原样发送事件 JSON（自建接收端用）
    Raw,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default)]
    pub pid_file: Option<std::path::PathBuf>,
    #[serde(default)]
    pub log_dir: Option<std::path::PathBuf>,
    /// 本机在节点列表里的显示名；缺省用主机名。只影响展示，节点标识始终是 `local`。
    #[serde(default)]
    pub node_name: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// 崩溃 / 不健康 / 恢复 通知的 webhook 地址（钉钉、企微、飞书自定义机器人或自建端）。
    #[serde(default)]
    pub webhook_url: Option<String>,
    /// webhook 载荷格式，默认 dingtalk（钉钉与企微同形）。
    #[serde(default)]
    pub webhook_format: WebhookFormat,
    /// Linux 上 cgroup v2 硬限的落地目录；默认 `/sys/fs/cgroup`。
    /// 容器或 systemd 委派环境里指向自己有写权限的子树。
    #[serde(default)]
    pub cgroup_root: Option<std::path::PathBuf>,
    #[serde(default)]
    pub web: WebConfig,
    /// 纳管的 nginx / OpenResty / Caddy 实例：配置校验、重载与站点查看。
    #[serde(default)]
    pub webstack: crate::webstack::WebStackConfig,
    /// 纳管的数据库实例：巡检、查询、备份与配置。
    #[serde(default)]
    pub dbstack: crate::dbstack::DbStackConfig,
    /// 证书巡检与签发：扫描 Web 服务配置里的证书，也可显式登记。
    #[serde(default)]
    pub certs: crate::cert::CertConfig,
    /// 基于 ACP 的外部 agent：会话、权限档位与子进程定义。
    #[serde(default)]
    pub agent: crate::config::AgentConfig,
    /// 自更新：来源、频率与自动安装策略。
    #[serde(default)]
    pub update: UpdateConfig,
}

impl DaemonConfig {
    /// 需要发通知时返回 `(url, 载荷格式)`；未配置或空白视为关闭。
    #[must_use]
    pub fn notify_target(&self) -> Option<(&str, WebhookFormat)> {
        let url = self.webhook_url.as_deref()?;
        if url.trim().is_empty() {
            return None;
        }
        Some((url, self.webhook_format))
    }
}

/// Web 服务配置：监听地址、端口、跨域来源、文件浏览白名单与内置终端开关。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebConfig {
    pub addr: Option<String>,
    pub port: Option<u16>,
    #[serde(default)]
    pub cors_origins: Vec<String>,
    /// 文件管理接口允许的根目录；为空表示不限制。
    /// 相对路径以配置文件所在目录为基准，加载后由调用方解析成绝对路径。
    #[serde(default)]
    pub fs_roots: Vec<std::path::PathBuf>,
    /// 是否允许通过接口修改文件：新建、上传、保存、改名、复制、删除。
    /// 默认关闭；关闭时仍可浏览、预览与下载。开启写权限后对外监听必须配置 `api_key`。
    #[serde(default)]
    pub fs_write: bool,
    /// 是否开放 WebUI 内置终端。默认关闭；开启后等于把 shell 交给能访问面板的人。
    /// 监听非回环地址时必须配置 `api_key`，否则守护进程拒绝启动。
    #[serde(default)]
    pub terminal: bool,
    /// 是否允许在面板里保存配置。默认开启：设置页把 `[daemon]` 与 `[[nodes]]` 搬到浏览器，
    /// 改完直接写盘。对外监听且没有 `api_key` 时这项不生效，面板转入只读。
    #[serde(default = "default_true")]
    pub config_write: bool,
}

/// 多数开关的默认值；与 `#[serde(default)]` 的 false 区分开。
fn default_true() -> bool {
    true
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            addr: Some(DEFAULT_BIND_ADDR.into()),
            port: Some(DEFAULT_PORT),
            cors_origins: Vec::new(),
            fs_roots: Vec::new(),
            fs_write: false,
            terminal: false,
            config_write: true,
        }
    }
}

impl WebConfig {
    /// 校验文件浏览白名单：每个条目都指向一个具体目录，空条目会把整份配置目录放出去。
    ///
    /// # Errors
    /// 条目为空或只是空白时返回 `GuguError::ConfigError`。
    pub fn validate(&self) -> crate::error::Result<()> {
        for (index, root) in self.fs_roots.iter().enumerate() {
            if root.as_os_str().to_string_lossy().trim().is_empty() {
                return Err(crate::error::GuguError::ConfigError(format!(
                    "daemon.web.fs_roots 第 {} 项为空，写具体目录",
                    index + 1
                )));
            }
        }
        Ok(())
    }

    /// 设置页保存配置的门槛：开关打开，且面板不是「对外监听又没有 API Key」。
    ///
    /// 返回只读原因，可写时为空。面板接口与 `gugu check` 共用这一判断，
    /// 免得命令行说能存、面板却按键不动。
    ///
    /// 这一项不参与启动门槛：默认部署监听 `0.0.0.0` 又没配 Key，直接拒绝启动会
    /// 把既有部署拦在门外。退一步只把面板转为只读，暴露面并没有变大。
    #[must_use]
    pub fn config_blocked(&self, api_key: Option<&str>) -> Option<String> {
        if !self.config_write {
            return Some(
                "daemon.web.config_write 为 false：设置页只能查看，改配置需要手工编辑文件"
                    .to_string(),
            );
        }
        let addr = self.addr.as_deref().unwrap_or(DEFAULT_BIND_ADDR);
        if crate::net::host_is_loopback(addr) || api_key.is_some_and(|key| !key.trim().is_empty()) {
            return None;
        }
        Some(format!(
            "监听地址 {addr} 不是回环地址且未配置 daemon.api_key：任何能访问面板的人都能改守护进程配置，\
             因此保存被关闭。请配置 daemon.api_key（或 GUGU_API_KEY），或把 daemon.web.addr 设为 127.0.0.1。"
        ))
    }
}
