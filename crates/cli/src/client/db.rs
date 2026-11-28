//! `gugu db`：查看纳管的数据库实例、巡检配置、读取配置文件。
//!
//! 巡检与配置读取都在服务端完成：实例发现、文件头解析与命令调用只有一处实现，
//! CLI 不自己读数据库配置。

use anyhow::Result;
use gugu_core::dbstack::{
    BackupFile, BackupOutcome, CheckReport, ConfigFile, ConfigSaved, InstanceDetail, InstanceView,
    QueryResult,
};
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

/// 备份清单，形状与 `GET /api/v1/dbstack/{name}/backups` 对齐。
#[derive(Debug, Deserialize, serde::Serialize)]
pub(crate) struct BackupListing {
    pub(crate) dir: String,
    pub(crate) keep: usize,
    pub(crate) backups: Vec<BackupFile>,
}

/// 写操作只回一句话。
#[derive(Debug, Deserialize)]
struct Message {
    message: String,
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

        DbAction::Backup { name, json } => {
            let outcome: BackupOutcome =
                super::post_json(api, &format!("{}/backups", item_path(name))).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&outcome)?);
                return Ok(());
            }
            super::output::print_db_backup(&outcome);
        }

        DbAction::Backups { name, json } => {
            let listing: BackupListing =
                get_json(api, &format!("{}/backups", item_path(name))).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
                return Ok(());
            }
            super::output::print_db_backups(&listing);
        }

        DbAction::Restore { name, file } => {
            let body = serde_json::json!({ "file": file });
            let message: Message =
                super::post_json_body(api, &format!("{}/restore", item_path(name)), &body).await?;
            println!("{}", message.message);
        }

        DbAction::Save { name, path, file } => {
            let content = super::read_content(file.as_deref())?;
            let body = serde_json::json!({ "content": content, "path": path });
            let saved: ConfigSaved =
                super::put_json_body(api, &format!("{}/config", item_path(name)), &body).await?;
            println!("已保存 {}（备份 {}）", saved.path, saved.backup);
            println!("配置在实例重启后生效；重启用 gugu db reload {name}");
            super::output::print_db_findings(&saved.findings);
        }

        DbAction::Start { name } => {
            let message: Message =
                super::post_json(api, &format!("{}/start", item_path(name))).await?;
            println!("{}", message.message);
        }

        DbAction::Stop { name } => {
            let message: Message =
                super::post_json(api, &format!("{}/stop", item_path(name))).await?;
            println!("{}", message.message);
        }

        DbAction::Restart { name } => {
            let message: Message =
                super::post_json(api, &format!("{}/restart", item_path(name))).await?;
            println!("{}", message.message);
        }

        DbAction::Reload { name } => {
            let message: Message =
                super::post_json(api, &format!("{}/reload", item_path(name))).await?;
            println!("{}", message.message);
        }

        DbAction::RmBackup { name, file } => {
            let message: Message = super::delete_json(
                api,
                &format!("{}/backups/{}", item_path(name), encode_path_segment(file)),
            )
            .await?;
            println!("{}", message.message);
        }
    }
    Ok(())
}

fn item_path(name: &str) -> String {
    format!("/api/v1/dbstack/{}", encode_path_segment(name))
}
