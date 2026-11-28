//! `gugu db`：查看纳管的数据库实例、巡检配置、读取配置文件。
//!
//! 巡检与配置读取都在服务端完成：实例发现、文件头解析与命令调用只有一处实现，
//! CLI 不自己读数据库配置。

use anyhow::Result;
use gugu_core::dbstack::{CheckReport, ConfigFile, InstanceDetail, InstanceView, QueryResult};
use gugu_core::net::encode_path_segment;
use serde::Deserialize;

use super::{get_json, ApiHelper};
use crate::DbAction;

/// 列表响应，形状与 `GET /api/v1/dbstack` 对齐。
#[derive(Debug, Deserialize, serde::Serialize)]
struct DbList {
    write: bool,
    instances: Vec<InstanceView>,
    problems: Vec<String>,
}

pub(super) async fn dispatch(api: &ApiHelper<'_>, action: &DbAction) -> Result<()> {
    match action {
        DbAction::List { json } => {
            let list: DbList = get_json(api, "/api/v1/dbstack").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(());
            }
            super::output::print_db_instances(&list.instances, list.write);
            for problem in &list.problems {
                eprintln!("配置问题: {problem}");
            }
        }

        DbAction::Status { name, json } => {
            let detail: InstanceDetail = get_json(api, &item_path(name)).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&detail)?);
                return Ok(());
            }
            super::output::print_db_detail(&detail);
        }

        DbAction::Check { name, json } => {
            let report: CheckReport =
                super::post_json(api, &format!("{}/check", item_path(name))).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                super::output::print_db_check(&report);
            }
            if !report.ok {
                anyhow::bail!("{name} 的巡检发现错误级问题");
            }
        }

        DbAction::Config { name, path } => {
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
            if file.redacted {
                eprintln!("（口令值已遮盖）");
            }
        }

        DbAction::Query {
            name,
            statement,
            limit,
            json,
        } => {
            let body = serde_json::json!({ "statement": statement, "limit": limit });
            let result: QueryResult =
                super::post_json_body(api, &format!("{}/query", item_path(name)), &body).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                super::output::print_db_query(&result);
            }
            if !result.ok {
                // 客户端原话已经给出，退出码让脚本能判断这条语句没成功。
                anyhow::bail!("语句执行失败");
            }
        }
    }
    Ok(())
}

fn item_path(name: &str) -> String {
    format!("/api/v1/dbstack/{}", encode_path_segment(name))
}
