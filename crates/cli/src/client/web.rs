//! `gugu web`：查看纳管的 nginx / OpenResty / Caddy 实例、校验配置、重载与改配置。
//!
//! 校验与重载都走服务端：项目里只有一个地方能执行这两个命令，CLI 不自己起进程。

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use gugu_core::net::encode_path_segment;
use gugu_core::webstack::{
    CheckReport, ConfigFile, ConfigSaved, InstanceDetail, InstanceView, Parse,
};
use serde::Deserialize;

use super::{get_json, ApiHelper};
use crate::WebAction;

/// 列表响应，形状与 `GET /api/v1/webstack` 对齐。
#[derive(Debug, Deserialize, serde::Serialize)]
struct WebList {
    write: bool,
    instances: Vec<InstanceView>,
    problems: Vec<String>,
}

pub(super) async fn dispatch(api: &ApiHelper<'_>, action: &WebAction) -> Result<()> {
    match action {
        WebAction::List { json } => {
            let list: WebList = get_json(api, "/api/v1/webstack").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(());
            }
            super::output::print_web_instances(&list.instances, list.write);
            for problem in &list.problems {
                eprintln!("配置问题: {problem}");
            }
        }

        WebAction::Status { name, json } => {
            let detail: InstanceDetail = get_json(api, &item_path(name)).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&detail)?);
                return Ok(());
            }
            super::output::print_web_detail(&detail);
        }

        WebAction::Sites { name, json } => {
            let parsed: Parse = get_json(api, &format!("{}/sites", item_path(name))).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&parsed)?);
                return Ok(());
            }
            super::output::print_web_sites(&parsed.sites);
            for warning in &parsed.warnings {
                eprintln!("解析告警: {warning}");
            }
        }

        WebAction::Test { name } => {
            let report: CheckReport =
                get_json_post(api, &format!("{}/test", item_path(name))).await?;
            super::output::print_web_check(&report);
            if !report.ok {
                anyhow::bail!("{name} 的配置没有通过校验");
            }
        }

        WebAction::Reload { name } => {
            let report: CheckReport =
                get_json_post(api, &format!("{}/reload", item_path(name))).await?;
            super::output::print_web_check(&report);
            println!("{name} 已重新加载配置");
        }

        WebAction::Config { name, path } => {
            let query = path
                .as_deref()
                .map(|path| format!("?path={}", encode_path_segment(path)))
                .unwrap_or_default();
            let file: ConfigFile =
                get_json(api, &format!("{}/config{query}", item_path(name))).await?;
            if file.truncated {
                eprintln!("（只显示开头一段，共 {} 字节）", file.bytes);
            }
            print!("{}", file.content);
            if !file.content.ends_with('\n') {
                println!();
            }
        }

        WebAction::Save { name, path, file } => {
            let content = read_content(file.as_deref())?;
            let body = serde_json::json!({ "content": content, "path": path });
            let resp = api
                .request(reqwest::Method::PUT, &format!("{}/config", item_path(name)))
                .json(&body)
                .send()
                .await
                .context("无法连接到守护进程")?;
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                return Err(super::api_error(status, &text));
            }
            let saved: ConfigSaved = resp.json().await.context("解析保存结果失败")?;
            println!("已保存 {}（备份 {}）", saved.path, saved.backup);
            print!("{}", saved.check.output);
            if !saved.check.output.ends_with('\n') && !saved.check.output.is_empty() {
                println!();
            }
            println!("校验通过（{} ms）", saved.check.elapsed_ms);
        }
    }
    Ok(())
}

fn item_path(name: &str) -> String {
    format!("/api/v1/webstack/{}", encode_path_segment(name))
}

/// POST 一个不读请求体的动作，并把 JSON 结果解出来。
async fn get_json_post<T: serde::de::DeserializeOwned>(
    api: &ApiHelper<'_>,
    path: &str,
) -> Result<T> {
    let resp = api.post(path).send().await.context("无法连接到守护进程")?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(super::api_error(status, &text));
    }
    serde_json::from_str(&text).with_context(|| format!("解析 {path} 的响应失败"))
}

/// 保存内容来源：`--file` 指到本地文件，缺省从标准输入读。
fn read_content(file: Option<&Path>) -> Result<String> {
    match file {
        Some(path) => {
            std::fs::read_to_string(path).with_context(|| format!("读取 {} 失败", path.display()))
        }
        None => {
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
