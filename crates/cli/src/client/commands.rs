//! 进程与运维类子命令：状态、启停、日志、历史、审计与热重载。
//!
//! 每个分支只做三件事：拼请求、取响应、交给 [`super::output`] 打印。
//! 共用的动作入口是 [`super::post_action`]，错误口径由 [`super::get_json`] 统一。

use anyhow::Result;
use gugu_core::logs::{LogEncoding, LogSearchReport};
use gugu_core::process::LogEntry;
use std::collections::HashMap;

use super::types;
use super::{get_json, output, parse_log_format, post_action, query_string, ApiHelper, Commands};

pub(super) async fn dispatch(api: &ApiHelper<'_>, command: &Commands) -> Result<()> {
    match command {
        Commands::Status { json } => {
            let processes: Vec<gugu_core::process::ProcessInfo> =
                get_json(api, "/api/v1/processes").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&processes)?);
            } else {
                output::print_status_table(&processes);
            }
        }

        Commands::List { json } => {
            let processes: Vec<gugu_core::process::ProcessInfo> =
                get_json(api, "/api/v1/processes").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&processes)?);
            } else {
                output::print_list_table(&processes);
            }
        }

        Commands::Start { name } => {
            post_action(api, &format!("/api/v1/processes/{name}/start")).await?;
        }

        Commands::Stop { name } => {
            post_action(api, &format!("/api/v1/processes/{name}/stop")).await?;
        }

        Commands::Restart { name } => {
            post_action(api, &format!("/api/v1/processes/{name}/restart")).await?;
        }

        Commands::Add { name, opts } => {
            let mut env_map = HashMap::new();
            for e in &opts.env {
                if let Some((k, v)) = e.split_once('=') {
                    env_map.insert(k.to_string(), v.to_string());
                }
            }
            let log_format = match opts.log_format.as_deref() {
                None => None,
                Some(raw) => Some(parse_log_format(raw)?),
            };
            let encoding = opts
                .encoding
                .as_deref()
                .map(|raw| raw.parse::<LogEncoding>().map_err(anyhow::Error::msg))
                .transpose()?;
            let body = serde_json::json!({
                "command": opts.command,
                "args": opts.args,
                "working_dir": opts.dir,
                "env": env_map,
                "auto_start": !opts.no_auto_start,
                "auto_restart": !opts.no_auto_restart,
                "max_restarts": opts.max_restarts,
                "restart_delay_secs": opts.restart_delay,
                "stop_timeout_secs": opts.stop_timeout,
                "stdout_log": opts.stdout_log,
                "stderr_log": opts.stderr_log,
                "log_format": log_format,
                "encoding": encoding,
                "cpu_max": opts.cpu_max,
                "memory_max": opts.memory_max,
                "pids_max": opts.pids_max,
                "listen_ports": opts.port,
                "port_check": !opts.no_port_check,
                "ready_timeout_secs": opts.ready_timeout,
                "start_now": opts.start,
            });
            let resp = api
                .post(&format!("/api/v1/processes/{name}"))
                .json(&body)
                .send()
                .await?;
            super::print_api_response(resp).await?;
        }

        Commands::Remove { name } => {
            let resp = api
                .delete(&format!("/api/v1/processes/{name}"))
                .send()
                .await?;
            super::print_api_response(resp).await?;
        }

        Commands::Logs {
            name,
            lines,
            level,
            query,
            stream,
            file,
            budget_mb,
            limit,
        } => {
            let mut params: Vec<(&str, String)> = Vec::new();
            if let Some(raw) = level {
                params.push(("level", raw.clone()));
            }
            if let Some(raw) = query {
                params.push(("q", raw.clone()));
            }
            if let Some(raw) = stream {
                params.push(("stream", raw.clone()));
            }

            if *file {
                params.push(("limit", limit.to_string()));
                params.push(("budget_mb", budget_mb.to_string()));
                let url = format!(
                    "/api/v1/processes/{name}/logs/search?{}",
                    query_string(&params)
                );
                let report: LogSearchReport = get_json(api, &url).await?;
                output::print_log_report(&report);
            } else {
                params.push(("lines", lines.to_string()));
                let url = format!("/api/v1/processes/{name}/logs?{}", query_string(&params));
                let logs: Vec<LogEntry> = get_json(api, &url).await?;
                output::print_log_entries(&logs);
            }
        }

        Commands::History {
            name,
            minutes,
            json,
        } => {
            let body: types::HistoryResponse = get_json(
                api,
                &format!("/api/v1/processes/{name}/history?minutes={minutes}"),
            )
            .await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                output::print_history_table(name, &body.points);
            }
        }

        Commands::Exits {
            name,
            minutes,
            limit,
            json,
        } => {
            let body: types::ExitsResponse = get_json(
                api,
                &format!("/api/v1/processes/{name}/exits?minutes={minutes}&limit={limit}"),
            )
            .await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                output::print_exits(name, &body.events, &body.stats);
            }
        }

        Commands::Net { minutes, json } => {
            let body: types::SystemResponse =
                get_json(api, &format!("/api/v1/system?minutes={minutes}")).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                output::print_net_table(&body.points, body.latest.as_ref());
            }
        }

        Commands::Audit {
            limit,
            action,
            failed,
            since,
            json,
        } => {
            let mut params: Vec<(&str, String)> = vec![("limit", limit.to_string())];
            if let Some(action) = action {
                params.push(("action", action.clone()));
            }
            if *failed {
                params.push(("ok", "false".to_string()));
            }
            if *since > 0 {
                params.push(("since_minutes", since.to_string()));
            }
            let body: types::AuditResponse =
                get_json(api, &format!("/api/v1/audit?{}", query_string(&params))).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&body)?);
            } else {
                output::print_audit(&body.entries, body.retention_days);
            }
        }

        Commands::Reload => {
            post_action(api, "/api/v1/reload").await?;
        }

        // 更新、文件、Web 与本地命令由 run_client 直接分流，不进入本模块。
        _ => anyhow::bail!("该命令不属于进程与运维类"),
    }

    Ok(())
}
