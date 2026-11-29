//! `gugu agent`：驱动 ACP agent 的会话管理。
//!
//! 会话由中心节点持有，agent 子进程也跟着中心节点；会话作用于哪台节点由
//! `--on` 指定，与全局 `--node`（向哪台守护进程发请求）是两件事，
//! 因此这里的请求一律直连中心节点。

use anyhow::{Context, Result};
use gugu_server::agent::{AgentView, PromptResult, SessionDetail, SessionMeta};
use serde::Deserialize;

use super::{api_error, get_json, post_json, post_json_body, ApiHelper};
use crate::AgentAction;

/// `GET /api/v1/agent` 的形状：只取 CLI 用得到的字段。
#[derive(Debug, Deserialize, serde::Serialize)]
struct Overview {
    enabled: bool,
    terminal: bool,
    allow: Vec<String>,
    agents: Vec<AgentView>,
}

#[derive(Debug, Deserialize, serde::Serialize)]
struct Sessions {
    enabled: bool,
    sessions: Vec<SessionMeta>,
}

#[derive(Debug, Deserialize)]
struct Ok0 {
    #[allow(dead_code)]
    ok: bool,
}

pub(super) async fn dispatch(api: &ApiHelper<'_>, action: &AgentAction) -> Result<()> {
    match action {
        AgentAction::List { json } => {
            let body: Sessions = get_json(api, "/api/v1/agent/sessions").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&body)?);
                return Ok(());
            }
            if !body.enabled {
                println!("agent 功能未启用：在配置里打开 daemon.agent.enabled 并定义 agent");
            }
            super::output::print_agent_sessions(&body.sessions);
        }

        AgentAction::Agents { json } => {
            let overview: Overview = get_json(api, "/api/v1/agent").await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&overview)?);
                return Ok(());
            }
            super::output::print_agent_definitions(
                &overview.agents,
                &overview.allow,
                overview.enabled,
                overview.terminal,
            );
        }

        AgentAction::New {
            agent,
            policy,
            cwd,
            title,
            on,
            json,
        } => {
            let body = serde_json::json!({
                "agent": agent,
                "policy": policy.as_str(),
                "cwd": cwd,
                "title": title,
                "node": on,
            });
            let meta: SessionMeta = post_json_body(api, "/api/v1/agent/sessions", &body).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                println!(
                    "已创建会话 {}（{}，{}）",
                    meta.id,
                    meta.title,
                    meta.status.as_str()
                );
                println!("工作目录 {}，权限档位 {}", meta.cwd, meta.policy);
                println!("用 `gugu agent prompt {} \"...\"` 开始对话", meta.id);
            }
        }

        AgentAction::Show { id, events, json } => {
            let path = format!("/api/v1/agent/sessions/{id}?limit={events}");
            let detail: SessionDetail = get_json(api, &path).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&detail)?);
                return Ok(());
            }
            super::output::print_agent_detail(&detail);
        }

        AgentAction::Prompt { id, text, json } => {
            let body = serde_json::json!({ "text": text.join(" ") });
            // 一轮提示可能跑很久，服务端按配置的 turn_timeout_secs 兜底。
            let result: PromptResult =
                post_json_body(api, &format!("/api/v1/agent/sessions/{id}/prompt"), &body).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&result)?);
                return Ok(());
            }
            // 回复正文在事件里，提示返回后取最近一段回放出来。
            let detail: SessionDetail =
                get_json(api, &format!("/api/v1/agent/sessions/{id}?limit=200")).await?;
            super::output::print_agent_reply(&detail.events, &result);
        }

        AgentAction::Cancel { id } => {
            let _: Ok0 = post_json(api, &format!("/api/v1/agent/sessions/{id}/cancel")).await?;
            println!("已请求取消 {id} 的当前一轮");
        }

        AgentAction::Close { id, json } => {
            let meta: SessionMeta =
                post_json(api, &format!("/api/v1/agent/sessions/{id}/close")).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                println!(
                    "会话 {} 已关闭，历史保留在 {} 的 agent 记录目录里",
                    meta.id, meta.node_label
                );
            }
        }

        AgentAction::Resume { id, json } => {
            let meta: SessionMeta =
                post_json(api, &format!("/api/v1/agent/sessions/{id}/resume")).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                println!("会话 {} 已续接（{}）", meta.id, meta.status.as_str());
            }
        }

        AgentAction::Rm { id } => {
            let resp = api
                .delete(&format!("/api/v1/agent/sessions/{id}"))
                .send()
                .await
                .context("无法连接到守护进程")?;
            let status = resp.status();
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(api_error(status, &text));
            }
            println!("会话 {id} 的记录已删除");
        }
    }
    Ok(())
}
