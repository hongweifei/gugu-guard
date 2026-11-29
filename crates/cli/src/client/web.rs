//! `gugu web`：查看纳管的 nginx / OpenResty / Caddy 实例、校验配置、重载与改配置。
//!
//! 校验与重载都走服务端：项目里只有一个地方能执行这两个命令，CLI 不自己起进程。

use anyhow::Result;
use gugu_core::net::encode_path_segment;
use gugu_core::webstack::{
    CheckReport, ConfigFile, ConfigSaved, InstanceDetail, InstanceView, Parse,
};
use serde::Deserialize;

use super::{get_json, put_json_body, read_content, ApiHelper};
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
                super::post_json(api, &format!("{}/test", item_path(name))).await?;
            super::output::print_web_check(&report);
            if !report.ok {
                anyhow::bail!("{name} 的配置没有通过校验");
            }
        }

        WebAction::Reload { name } => {
            let report: CheckReport =
                super::post_json(api, &format!("{}/reload", item_path(name))).await?;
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
            let saved: ConfigSaved =
                put_json_body(api, &format!("{}/config", item_path(name)), &body).await?;
            println!("已保存 {}（备份 {}）", saved.path, saved.backup);
            print!("{}", saved.check.output);
            if !saved.check.output.ends_with('\n') && !saved.check.output.is_empty() {
                println!();
            }
            println!("校验通过（{} ms）", saved.check.elapsed_ms);
        }

        WebAction::Cert { action } => super::cert::dispatch(api, action).await?,
    }
    Ok(())
}

fn item_path(name: &str) -> String {
    format!("/api/v1/webstack/{}", encode_path_segment(name))
}
