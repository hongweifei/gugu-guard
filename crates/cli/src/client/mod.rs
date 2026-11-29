//! CLI 客户端：连接守护进程 HTTP API，分发子命令并输出结果。
//!
//! 传输与输出分开：本文件只管请求（含 `--node` 的代理路径改写）与错误口径，
//! 表格、日志行与格式化在 [`output`]，响应体形状在 [`types`]；
//! 各命令域按职责分文件：[`commands`] 进程与运维、[`update`] 更新、
//! [`fs`] 文件管理、[`web`] Web 服务器、[`cert`] 证书、[`agent`] ACP 会话。

mod agent;
mod cert;
mod commands;
mod db;
mod fs;
mod output;
mod types;
mod update;
mod web;

use anyhow::{Context, Result};
use gugu_core::config::{AppConfig, DEFAULT_BIND_ADDR, DEFAULT_PORT, LOCALHOST};
use gugu_core::net::{encode_path_segment, node_path_segment};
use std::path::Path;

pub(crate) use crate::Commands;

struct ApiHelper<'a> {
    client: &'a reqwest::Client,
    base: &'a str,
    key: Option<&'a str>,
    /// 已规范化的从节点标识；None 表示本机。
    node: Option<String>,
    /// 已转义的从节点路径段；None 表示直连本机守护进程。
    node_segment: Option<String>,
}

impl<'a> ApiHelper<'a> {
    /// `node` 为空、空白或 `local` 时直连本机；其余按路径段校验并转义后存下来，
    /// 非法标识在发请求之前就报错，不会静默落到本机接口上。
    fn new(
        client: &'a reqwest::Client,
        base: &'a str,
        key: Option<&'a str>,
        node: Option<&str>,
    ) -> Result<Self> {
        let node = node
            .map(str::trim)
            .filter(|node| !node.is_empty() && *node != gugu_core::config::LOCAL_NODE_NAME);
        let node_segment = match node {
            Some(name) => Some(node_path_segment(name).ok_or_else(|| {
                anyhow::anyhow!("节点标识 '{name}' 不能放进 URL 路径，检查 --node")
            })?),
            None => None,
        };
        Ok(Self {
            client,
            base,
            key,
            node: node.map(str::to_string),
            node_segment,
        })
    }

    /// 当前选中的节点标识；本机返回 None。
    fn node_name(&self) -> Option<&str> {
        self.node.as_deref()
    }

    /// 直连中心节点：跨节点搬运要在 body 里点名两端，不能走 `--node` 的代理前缀。
    fn direct(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let builder = self.client.request(method, format!("{}{path}", self.base));
        match self.key {
            Some(key) => builder.bearer_auth(key),
            None => builder,
        }
    }

    /// 实际请求地址：指定从节点时改走中心节点的代理路径 `/api/v1/nodes/{node}/...`。
    fn url(&self, path: &str) -> String {
        match &self.node_segment {
            Some(segment) => {
                let rest = path.strip_prefix("/api/v1").unwrap_or(path);
                format!("{}/api/v1/nodes/{segment}{rest}", self.base)
            }
            None => format!("{}{path}", self.base),
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let builder = self.client.request(method, self.url(path));
        match self.key {
            Some(key) => builder.bearer_auth(key),
            None => builder,
        }
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::GET, path)
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::POST, path)
    }

    fn delete(&self, path: &str) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::DELETE, path)
    }
}

pub(crate) fn get_server_url(config_path: &Path, explicit: Option<&str>) -> Result<String> {
    if let Some(url) = explicit {
        return Ok(url.to_string());
    }
    let config = AppConfig::load(config_path).context("加载配置文件失败")?;
    let addr = config.daemon.web.addr.as_deref().unwrap_or(LOCALHOST);
    let port = config.daemon.web.port.unwrap_or(DEFAULT_PORT);
    let connect_addr = if addr == DEFAULT_BIND_ADDR {
        LOCALHOST
    } else {
        addr
    };
    Ok(format!("http://{connect_addr}:{port}"))
}

pub(crate) fn get_api_key(config_path: &Path, explicit: Option<&str>) -> Result<Option<String>> {
    if let Some(key) = explicit {
        return Ok(Some(key.to_string()));
    }
    let config = AppConfig::load(config_path).ok();
    Ok(config.and_then(|c| c.daemon.api_key))
}

pub(crate) async fn run_client(
    command: &Commands,
    server_url: &str,
    api_key: Option<&str>,
    node: Option<&str>,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("gugu-cli/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("初始化 HTTP 客户端失败")?;
    let api = ApiHelper::new(&client, server_url, api_key, node)?;

    match command {
        Commands::Nodes { json } => {
            // 节点表是中心节点自己的概念，不受 --node 影响。
            let hub = ApiHelper::new(&client, server_url, api_key, None)?;
            let body: types::NodesResponse = get_json(&hub, "/api/v1/nodes").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                output::print_nodes_table(&body);
            }
        }

        Commands::Update {
            check,
            version,
            no_wait,
        } => {
            update::run(&api, *check, version.as_deref(), *no_wait).await?;
        }

        Commands::Fs { action } => fs::dispatch(&api, action).await?,

        Commands::Web { action } => web::dispatch(&api, action).await?,

        Commands::Db { action } => db::dispatch(&api, action).await?,

        Commands::Agent { action } => {
            // 会话由中心节点持有，会话落点是请求体里的字段，不走 --node 的代理前缀。
            let hub = ApiHelper::new(&client, server_url, api_key, None)?;
            agent::dispatch(&hub, action).await?;
        }

        // main 只把客户端命令交给这里；本地命令在 main 里就地处理。
        Commands::Run
        | Commands::Install { .. }
        | Commands::Uninstall { .. }
        | Commands::Check
        | Commands::ApplyUpdate { .. }
        | Commands::Daemon { .. } => {
            anyhow::bail!("本地命令不应进入客户端分发")
        }

        rest => commands::dispatch(&api, rest).await?,
    }

    Ok(())
}

/// 一个不带请求体的动作：POST 后统一打印服务端那句话。
async fn post_action(api: &ApiHelper<'_>, path: &str) -> Result<()> {
    let resp = api.post(path).send().await?;
    print_api_response(resp).await
}

/// 取一个 JSON 接口的响应体；非 2xx 时把服务端的一句话错误带出来
/// （代理到从节点时这里会显示「节点 web1 不可达」这类原因，而不是解析失败）。
async fn get_json<T: serde::de::DeserializeOwned>(api: &ApiHelper<'_>, path: &str) -> Result<T> {
    let resp = api.get(path).send().await.context("无法连接到守护进程")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    serde_json::from_str(&text).with_context(|| format!("解析 {path} 的响应失败"))
}

/// POST 一个不读请求体的动作，并把 JSON 结果解出来；失败走同一套错误口径。
async fn post_json<T: serde::de::DeserializeOwned>(api: &ApiHelper<'_>, path: &str) -> Result<T> {
    let resp = api.post(path).send().await.context("无法连接到守护进程")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    serde_json::from_str(&text).with_context(|| format!("解析 {path} 的响应失败"))
}

/// DELETE 一个动作，并把响应解成 `T`。
async fn delete_json<T: serde::de::DeserializeOwned>(api: &ApiHelper<'_>, path: &str) -> Result<T> {
    let resp = api
        .delete(path)
        .send()
        .await
        .context("无法连接到守护进程")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    serde_json::from_str(&text).with_context(|| format!("解析 {path} 的响应失败"))
}

/// 服务端错误响应统一取 `error` 字段；没有 JSON 就退回原文。
fn api_error(status: reqwest::StatusCode, text: &str) -> anyhow::Error {
    let message = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| text.trim().to_string());
    anyhow::anyhow!("请求失败 ({status}): {message}")
}

async fn print_api_response(resp: reqwest::Response) -> Result<()> {
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(api_error(status, &text));
    }
    let body: serde_json::Value = resp.json().await?;
    if let Some(msg) = body.get("message").and_then(serde_json::Value::as_str) {
        println!("{msg}");
    } else if let Some(err) = body.get("error").and_then(serde_json::Value::as_str) {
        eprintln!("错误: {err}");
    }
    Ok(())
}

/// POST 一个 JSON 请求体，并把响应解成 `T`。
async fn post_json_body<T: serde::de::DeserializeOwned>(
    api: &ApiHelper<'_>,
    path: &str,
    body: &serde_json::Value,
) -> Result<T> {
    let resp = api
        .post(path)
        .json(body)
        .send()
        .await
        .context("无法连接到守护进程")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    serde_json::from_str(&text).with_context(|| format!("解析 {path} 的响应失败"))
}

/// PUT 一个 JSON 请求体，并把响应解成 `T`。
async fn put_json_body<T: serde::de::DeserializeOwned>(
    api: &ApiHelper<'_>,
    path: &str,
    body: &serde_json::Value,
) -> Result<T> {
    let resp = api
        .request(reqwest::Method::PUT, path)
        .json(body)
        .send()
        .await
        .context("无法连接到守护进程")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    serde_json::from_str(&text).with_context(|| format!("解析 {path} 的响应失败"))
}

/// 写配置的内容来源：`--file` 指到本地文件，缺省从标准输入读。
fn read_content(file: Option<&Path>) -> Result<String> {
    match file {
        Some(path) => {
            std::fs::read_to_string(path).with_context(|| format!("读取 {} 失败", path.display()))
        }
        None => {
            use std::io::Read;
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string(&mut buffer)
                .context("读取标准输入失败")?;
            if buffer.is_empty() {
                anyhow::bail!("标准输入没有内容：用 --file 指定文件，或把配置从管道送进来");
            }
            Ok(buffer)
        }
    }
}

fn parse_log_format(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok("auto"),
        "json" => Ok("json"),
        "logfmt" => Ok("logfmt"),
        "text" => Ok("text"),
        other => anyhow::bail!("未知日志格式 {other}，可选 auto / json / logfmt / text"),
    }
}

/// 拼查询串：值按路径段同一套规则转义。
fn query_string(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", encode_path_segment(value)))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper<'a>(client: &'a reqwest::Client, node: Option<&'a str>) -> ApiHelper<'a> {
        ApiHelper::new(client, "http://hub:9090", Some("hub-secret"), node).expect("节点标识应合法")
    }

    #[test]
    fn local_node_requests_stay_on_the_hub_path() {
        let client = reqwest::Client::new();
        let api = helper(&client, None);
        assert_eq!(
            api.url("/api/v1/processes"),
            "http://hub:9090/api/v1/processes"
        );
        let api = helper(&client, Some("local"));
        assert_eq!(
            api.url("/api/v1/processes"),
            "http://hub:9090/api/v1/processes"
        );
    }

    #[test]
    fn remote_node_requests_use_the_proxy_prefix() {
        let client = reqwest::Client::new();
        let api = helper(&client, Some("web1"));
        assert_eq!(
            api.url("/api/v1/processes/api/start"),
            "http://hub:9090/api/v1/nodes/web1/processes/api/start"
        );
    }

    #[test]
    fn dotted_node_ids_are_rejected_before_the_request() {
        let client = reqwest::Client::new();
        for bad in ["..", ".", "a/b"] {
            let Err(err) = ApiHelper::new(&client, "http://hub:9090", None, Some(bad)) else {
                panic!("非法节点标识应在发请求前被拒绝: {bad}");
            };
            assert!(
                err.to_string().contains("URL 路径"),
                "{bad} 的错误应说明路径问题: {err}"
            );
        }
        // 空白标识与本机标识一样按「不指定节点」处理。
        assert_eq!(
            helper(&client, Some("  ")).url("/api/v1/status"),
            "http://hub:9090/api/v1/status"
        );
    }

    #[test]
    fn query_values_are_escaped() {
        assert_eq!(
            query_string(&[("q", "a b".to_string())]),
            "q=a%20b".to_string()
        );
    }
}
