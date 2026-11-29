//! 会话作用的节点：本机直接调 `gugu-core`，从节点走 HTTP。
//!
//! 中心的 agent 子进程只做协议与编排，文件与命令都落在会话选中的节点上。
//! 同一份能力在从节点以 `/api/v1/agent/exec/*` 暴露出来，中心按节点名转发，
//! 因此两种目标对上层是同一种调用。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use gugu_core::config::{path_to_forward_slashes, AgentPolicy};
use gugu_core::fs::{read as fs_read, write as fs_write, Scope};
use serde::{Deserialize, Serialize};

use super::policy::{decide_path, Verdict};
use super::terminal::{TerminalSpec, TerminalTable};
use crate::nodes::UpstreamNode;

/// 会话目标节点。
pub enum Target {
    Local,
    Remote(UpstreamNode),
}

impl Target {
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Remote(node) => node.name(),
        }
    }
}

/// 单次读取的默认行数，与 ACP 生态里常见实现的默认值一致。
const DEFAULT_LINES: u32 = 2000;
/// 单次读取允许的最大行数。
const MAX_LINES: u32 = 5000;

/// 会话对节点的访问入口。
pub struct Capability {
    pub target: Target,
    pub policy: AgentPolicy,
    pub cwd: PathBuf,
    /// 本机文件白名单；远程节点有自己的白名单，这里不参与判定。
    pub scope: Scope,
    pub terminal_enabled: bool,
    pub output_limit: usize,
    /// 等一条命令退出的上限，取 `daemon.agent.turn_timeout_secs`。
    pub turn_timeout: std::time::Duration,
    pub terminals: Arc<TerminalTable>,
    pub http: reqwest::Client,
}

impl Capability {
    /// 读文本文件，按 1-based 行号切片。
    ///
    /// # Errors
    /// 路径越界、文件不存在、是目录或读取失败时返回原因。
    pub async fn read_text(
        &self,
        path: &Path,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, String> {
        match &self.target {
            Target::Local => {
                let path = path.to_string_lossy().to_string();
                let scope = self.scope.clone();
                let job = tokio::task::spawn_blocking(move || {
                    let file = fs_read(&scope, &path, 0).map_err(|error| error.to_string())?;
                    Ok::<_, String>(slice_lines(&file.content, line, limit))
                });
                job.await.map_err(|error| format!("读取被中断: {error}"))?
            }
            Target::Remote(node) => {
                let body = ReadBody {
                    path: path_to_forward_slashes(path),
                    line,
                    limit,
                };
                self.post::<ReadResponse>(node, "/api/v1/agent/exec/read", &body)
                    .await
                    .map(|response| response.content)
            }
        }
    }

    /// 整体写入文本文件。
    ///
    /// # Errors
    /// 档位不允许、路径越界、父目录不存在或写入失败时返回原因。
    pub async fn write_text(&self, path: &Path, content: &str) -> Result<(), String> {
        match &self.target {
            Target::Local => {
                let raw = path_to_forward_slashes(path);
                let resolved = self
                    .scope
                    .resolve_new(&raw)
                    .map_err(|error| error.to_string())?;
                match decide_path(self.policy, &self.cwd, &resolved, true) {
                    Verdict::Allow => {}
                    Verdict::Deny(reason) => return Err(reason),
                }
                let scope = self.scope.clone();
                let content = content.to_string();
                let job = tokio::task::spawn_blocking(move || {
                    fs_write(&scope, &raw, &content, true)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                });
                job.await.map_err(|error| format!("写入被中断: {error}"))?
            }
            Target::Remote(node) => {
                if !self.policy.allows_write() {
                    return Err(deny_write(self.policy));
                }
                if self.policy.confines_to_workspace() && !within(&self.cwd, path) {
                    return Err(format!(
                        "路径 {} 不在会话工作目录内（workspace 档）",
                        path.display()
                    ));
                }
                let body = WriteBody {
                    path: path_to_forward_slashes(path),
                    content: content.to_string(),
                };
                self.post::<OkResponse>(node, "/api/v1/agent/exec/write", &body)
                    .await
                    .map(|_| ())
            }
        }
    }

    /// 启动一条命令，返回终端句柄。
    ///
    /// # Errors
    /// 档位不允许、命令执行被关闭、工作目录越界或启动失败时返回原因。
    pub async fn create_terminal(&self, spec: TerminalSpec) -> Result<String, String> {
        self.check_terminal(&spec.cwd)?;
        match &self.target {
            Target::Local => self.terminals.create(&spec),
            Target::Remote(node) => {
                let body = ExecBody {
                    command: spec.command,
                    args: spec.args,
                    env: spec.env,
                    cwd: path_to_forward_slashes(&spec.cwd),
                    output_limit: self.output_limit,
                };
                self.post::<ExecResponse>(node, "/api/v1/agent/exec/terminal", &body)
                    .await
                    .map(|response| response.id)
            }
        }
    }

    /// 取终端当前输出。
    ///
    /// # Errors
    /// 句柄不存在或节点不可达时返回原因。
    pub async fn terminal_output(&self, id: &str, limit: usize) -> Result<OutputChunk, String> {
        match &self.target {
            Target::Local => {
                let output = self.terminals.output(id, limit)?;
                Ok(OutputChunk {
                    text: output.text,
                    truncated: output.truncated,
                    exit_code: output.exit_code,
                })
            }
            Target::Remote(node) => {
                let body = OutputBody { limit };
                let url = format!("/api/v1/agent/exec/terminal/{id}/output");
                self.post::<OutputResponse>(node, &url, &body)
                    .await
                    .map(|response| OutputChunk {
                        text: response.output,
                        truncated: response.truncated,
                        exit_code: response.exit_code,
                    })
            }
        }
    }

    /// 等终端退出；`timeout` 给定时到点返回 `None`。
    ///
    /// # Errors
    /// 句柄不存在或节点不可达时返回原因。
    pub async fn terminal_wait(
        &self,
        id: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<Option<i32>, String> {
        match &self.target {
            Target::Local => match timeout {
                Some(timeout) => {
                    match tokio::time::timeout(
                        timeout.min(self.turn_timeout),
                        self.terminals.wait(id),
                    )
                    .await
                    {
                        Ok(result) => result,
                        Err(_) => Ok(None),
                    }
                }
                None => self.terminals.wait(id).await,
            },
            Target::Remote(node) => {
                let body = WaitBody {
                    timeout_ms: timeout
                        .map(|value| u64::try_from(value.as_millis()).unwrap_or(u64::MAX)),
                };
                let url = format!("/api/v1/agent/exec/terminal/{id}/wait");
                let response = self.post::<ExitResponse>(node, &url, &body).await?;
                Ok(response.exit_code)
            }
        }
    }

    /// 终止终端。
    ///
    /// # Errors
    /// 句柄不存在或节点不可达时返回原因。
    pub async fn terminal_kill(&self, id: &str) -> Result<(), String> {
        match &self.target {
            Target::Local => self.terminals.kill(id),
            Target::Remote(node) => {
                let url = format!("/api/v1/agent/exec/terminal/{id}/kill");
                self.post::<OkResponse>(node, &url, &EmptyBody {})
                    .await
                    .map(|_| ())
            }
        }
    }

    /// 释放终端句柄。
    ///
    /// # Errors
    /// 句柄不存在或节点不可达时返回原因。
    pub async fn terminal_release(&self, id: &str) -> Result<(), String> {
        match &self.target {
            Target::Local => self.terminals.release(id),
            Target::Remote(node) => {
                let url = format!("/api/v1/agent/exec/terminal/{id}");
                self.delete::<OkResponse>(node, &url).await.map(|_| ())
            }
        }
    }

    /// 会话结束时的收尾：本机终端直接关掉。
    pub fn close(&self) {
        if matches!(self.target, Target::Local) {
            self.terminals.close_all();
        }
    }

    fn check_terminal(&self, cwd: &Path) -> Result<(), String> {
        if !self.policy.allows_terminal() {
            return Err(format!("{} 档不允许执行命令", self.policy.as_str()));
        }
        if !self.terminal_enabled {
            return Err("agent 的命令执行已关闭（daemon.agent.terminal）".to_string());
        }
        if self.policy.confines_to_workspace() && !within(&self.cwd, cwd) {
            return Err(format!(
                "工作目录 {} 不在会话工作目录内（workspace 档）",
                cwd.display()
            ));
        }
        Ok(())
    }

    async fn post<T: serde::de::DeserializeOwned>(
        &self,
        node: &UpstreamNode,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, String> {
        let url = format!("{}{path}", node.base());
        let mut request = self.http.post(&url).json(body);
        if let Some(key) = node.api_key() {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("节点 {} 不可达: {error}", node.name()))?;
        decode(node, path, response).await
    }

    async fn delete<T: serde::de::DeserializeOwned>(
        &self,
        node: &UpstreamNode,
        path: &str,
    ) -> Result<T, String> {
        let url = format!("{}{path}", node.base());
        let mut request = self.http.delete(&url);
        if let Some(key) = node.api_key() {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("节点 {} 不可达: {error}", node.name()))?;
        decode(node, path, response).await
    }
}

async fn decode<T: serde::de::DeserializeOwned>(
    node: &UpstreamNode,
    path: &str,
    response: reqwest::Response,
) -> Result<T, String> {
    let status = response.status();
    let bytes: Bytes = response
        .bytes()
        .await
        .map_err(|error| format!("节点 {} 响应读取失败: {error}", node.name()))?;
    if !status.is_success() {
        let text = String::from_utf8_lossy(&bytes);
        let message = serde_json::from_slice::<ErrorBody>(&bytes)
            .map(|body| body.error)
            .unwrap_or_else(|_| text.trim().to_string());
        return Err(format!(
            "节点 {} 返回 {status}（{path}）: {message}",
            node.name()
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("节点 {} 的响应无法解析: {error}", node.name()))
}

/// 按行切片：`line` 是 1-based 起始行，`limit` 是行数上限。
#[must_use]
pub fn slice_lines(content: &str, line: Option<u32>, limit: Option<u32>) -> String {
    let start = line.unwrap_or(1).max(1) as usize - 1;
    let count = limit.unwrap_or(DEFAULT_LINES).clamp(1, MAX_LINES) as usize;
    content
        .lines()
        .skip(start)
        .take(count)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 目标路径是否落在工作目录内；两边都按绝对路径比较。
#[must_use]
pub fn within(workspace: &Path, candidate: &Path) -> bool {
    Scope::new(vec![workspace.to_path_buf()], false).contains(candidate)
}

fn deny_write(policy: AgentPolicy) -> String {
    format!("{} 档不允许写文件", policy.as_str())
}

/// 输出片段，本地与远程共用。
#[derive(Debug, Clone)]
pub struct OutputChunk {
    pub text: String,
    pub truncated: bool,
    pub exit_code: Option<i32>,
}

// ── 跨节点端点共用的请求与响应 ──────────────────────────

#[derive(Debug, Serialize, Deserialize)]
pub struct ReadBody {
    pub path: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ReadResponse {
    pub content: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WriteBody {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExecBody {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    pub cwd: String,
    #[serde(default)]
    pub output_limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExecResponse {
    pub id: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OutputBody {
    #[serde(default)]
    pub limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OutputResponse {
    pub output: String,
    pub truncated: bool,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WaitBody {
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExitResponse {
    #[serde(default)]
    pub exit_code: Option<i32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EmptyBody {}

#[derive(Debug, Serialize, Deserialize)]
pub struct OkResponse {
    pub ok: bool,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    error: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_sliced_from_a_one_based_start() {
        let content = "a\nb\nc\nd";
        assert_eq!(slice_lines(content, None, None), content);
        assert_eq!(slice_lines(content, Some(2), Some(2)), "b\nc");
        assert_eq!(
            slice_lines(content, Some(0), Some(1)),
            "a",
            "0 按第一行处理"
        );
        assert_eq!(
            slice_lines(content, Some(10), Some(2)),
            "",
            "越界的起点返回空"
        );
    }

    #[test]
    fn the_line_limit_is_clamped() {
        let content = (0..6000)
            .map(|index| index.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let sliced = slice_lines(&content, None, Some(100_000));
        assert_eq!(sliced.lines().count(), MAX_LINES as usize);
        assert_eq!(slice_lines(&content, None, Some(0)).lines().count(), 1);
    }

    #[test]
    fn workspace_membership_is_component_wise() {
        let workspace = if cfg!(windows) {
            PathBuf::from(r"D:\work\demo")
        } else {
            PathBuf::from("/work/demo")
        };
        assert!(within(&workspace, &workspace.join("src/main.rs")));
        let sibling = if cfg!(windows) {
            PathBuf::from(r"D:\work\demo2\main.rs")
        } else {
            PathBuf::from("/work/demo2/main.rs")
        };
        assert!(!within(&workspace, &sibling));
    }
}
