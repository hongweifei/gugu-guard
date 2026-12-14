//! 权限档位的落地判定：外部 agent 请求的每一项能力都在这里裁决。
//!
//! 三档的边界只在这一处定义：
//! - 只读：读文件、检索与推理放行，写文件与执行命令一律拒绝；
//! - 工作区内：读写与命令都限定在会话工作目录内，无法证明作用范围的请求拒绝；
//! - 完全允许：按节点自身的白名单与开关放行。
//!
//! 裁决结果同时写进会话事件与审计，面板上能看出 agent 申请了什么、为什么被拒。

use std::path::Path;

use agent_client_protocol::v1::schema::{ToolCallUpdate, ToolKind};
use gugu_core::config::{canonicalize_clean, AgentPolicy};
use gugu_core::fs::Scope;

/// 一次权限请求的裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// 放行。
    Allow,
    /// 拒绝，附一句可以直接展示的原因。
    Deny(String),
}

impl Verdict {
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// 判断工具调用在给定档位下是否放行。
#[must_use]
pub fn decide(policy: AgentPolicy, workspace: &Path, tool: &ToolCallUpdate) -> Verdict {
    let kind = tool.fields.kind.unwrap_or_default();
    match policy {
        AgentPolicy::Full => Verdict::Allow,
        AgentPolicy::ReadOnly => match kind {
            ToolKind::Read
            | ToolKind::Search
            | ToolKind::Think
            | ToolKind::Fetch
            | ToolKind::SwitchMode => Verdict::Allow,
            ToolKind::Edit => deny(policy, "写文件"),
            ToolKind::Delete => deny(policy, "删除文件"),
            ToolKind::Move => deny(policy, "改名或移动文件"),
            ToolKind::Execute => deny(policy, "执行命令"),
            _ => deny(policy, "无法判定副作用的操作"),
        },
        AgentPolicy::Workspace => match kind {
            ToolKind::Read
            | ToolKind::Search
            | ToolKind::Think
            | ToolKind::Fetch
            | ToolKind::SwitchMode => Verdict::Allow,
            _ => {
                let Some(locations) = tool.fields.locations.as_ref() else {
                    return deny(policy, "没有给出生效路径，无法确认在工作目录内");
                };
                if locations.is_empty() {
                    return deny(policy, "没有给出生效路径，无法确认在工作目录内");
                }
                // agent 可能上报 8.3 短名或符号链接写法，而作用域根目录是真实路径：
                // 比较前把两侧都归一成真实路径，否则同一目录会被判成「在外面」。
                let scope = Scope::new(vec![workspace.to_path_buf()], false);
                match locations
                    .iter()
                    .find(|location| !scope.contains(&canonicalize_clean(&location.path)))
                {
                    None => Verdict::Allow,
                    Some(outside) => Verdict::Deny(format!(
                        "路径 {} 不在会话工作目录内（workspace 档）",
                        outside.path.display()
                    )),
                }
            }
        },
    }
}

fn deny(policy: AgentPolicy, what: &str) -> Verdict {
    Verdict::Deny(format!("{} 档不允许{what}", policy.as_str()))
}

/// 文件读写在给定档位下是否放行；`path` 已解析成绝对路径。
///
/// 读在所有档位都放行，实际范围仍受节点的 `fs_roots` 约束；写在工作区内档
/// 要求目标落在会话工作目录内。
#[must_use]
pub fn decide_path(policy: AgentPolicy, workspace: &Path, path: &Path, write: bool) -> Verdict {
    if !write {
        return Verdict::Allow;
    }
    if !policy.allows_write() {
        return deny(policy, "写文件");
    }
    if policy.confines_to_workspace() {
        // agent 可能上报 8.3 短名或符号链接写法，比较前归一成真实路径。
        let scope = Scope::new(vec![workspace.to_path_buf()], false);
        if !scope.contains(&canonicalize_clean(path)) {
            return Verdict::Deny(format!(
                "路径 {} 不在会话工作目录内（workspace 档）",
                path.display()
            ));
        }
    }
    Verdict::Allow
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{ToolCallId, ToolCallLocation, ToolCallUpdateFields};
    use std::path::PathBuf;

    fn tool(kind: ToolKind, locations: Option<Vec<&str>>) -> ToolCallUpdate {
        let mut fields = ToolCallUpdateFields::new().kind(kind);
        if let Some(locations) = locations {
            fields = fields.locations(
                locations
                    .into_iter()
                    .map(ToolCallLocation::new)
                    .collect::<Vec<_>>(),
            );
        }
        ToolCallUpdate::new(ToolCallId::new("call-1"), fields)
    }

    fn workspace() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"D:\work\demo")
        } else {
            PathBuf::from("/work/demo")
        }
    }

    #[test]
    fn read_only_allows_reading_and_refuses_writing() {
        let policy = AgentPolicy::ReadOnly;
        assert!(decide(policy, &workspace(), &tool(ToolKind::Read, None)).is_allowed());
        assert!(decide(policy, &workspace(), &tool(ToolKind::Search, None)).is_allowed());
        for kind in [
            ToolKind::Edit,
            ToolKind::Delete,
            ToolKind::Move,
            ToolKind::Execute,
        ] {
            assert!(
                !decide(policy, &workspace(), &tool(kind, None)).is_allowed(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn workspace_accepts_paths_inside_and_refuses_paths_outside() {
        let policy = AgentPolicy::Workspace;
        let inside = if cfg!(windows) {
            r"D:\work\demo\src\main.rs"
        } else {
            "/work/demo/src/main.rs"
        };
        let outside = if cfg!(windows) {
            r"D:\work\other\main.rs"
        } else {
            "/work/other/main.rs"
        };
        assert!(decide(
            policy,
            &workspace(),
            &tool(ToolKind::Edit, Some(vec![inside]))
        )
        .is_allowed());
        let verdict = decide(
            policy,
            &workspace(),
            &tool(ToolKind::Edit, Some(vec![outside])),
        );
        assert!(!verdict.is_allowed());
        assert!(matches!(verdict, Verdict::Deny(message) if message.contains("工作目录")));
    }

    #[test]
    fn workspace_refuses_when_the_scope_cannot_be_proven() {
        let policy = AgentPolicy::Workspace;
        for kind in [ToolKind::Execute, ToolKind::Edit, ToolKind::Other] {
            assert!(
                !decide(policy, &workspace(), &tool(kind, None)).is_allowed(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn full_access_allows_everything() {
        let policy = AgentPolicy::Full;
        for kind in [
            ToolKind::Read,
            ToolKind::Edit,
            ToolKind::Delete,
            ToolKind::Move,
            ToolKind::Execute,
            ToolKind::Other,
        ] {
            assert!(
                decide(policy, &workspace(), &tool(kind, None)).is_allowed(),
                "{kind:?}"
            );
        }
    }

    /// agent 上报的路径与真实路径写法不同时仍算同一个目录：作用域根目录是真实路径，
    /// 请求方给的是符号链接写法（Windows 上对应 8.3 短名），比较前两侧都要归一。
    #[cfg(unix)]
    #[test]
    fn workspace_compares_real_paths_behind_links() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!(
            "gugu-policy-links-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        let real = root.join("real");
        std::fs::create_dir_all(&real).expect("建真实目录");
        let link = root.join("link");
        symlink(&real, &link).expect("建符号链接");
        std::fs::write(real.join("notes.md"), "x").expect("写工作目录内的文件");
        std::fs::write(root.join("outside.md"), "x").expect("写工作目录外的文件");

        let inside = link.join("notes.md");
        let outside = root.join("outside.md");
        let policy = AgentPolicy::Workspace;
        let edit = |path: &Path| {
            ToolCallUpdate::new(
                ToolCallId::new("call-1"),
                ToolCallUpdateFields::new()
                    .kind(ToolKind::Edit)
                    .locations(vec![ToolCallLocation::new(path.to_path_buf())]),
            )
        };

        assert!(decide(policy, &real, &edit(&inside)).is_allowed());
        assert!(decide_path(policy, &real, &inside, true).is_allowed());
        assert!(!decide(policy, &real, &edit(&outside)).is_allowed());
        assert!(!decide_path(policy, &real, &outside, true).is_allowed());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_writes_follow_the_policy_and_the_workspace() {
        let inside = workspace().join("notes.md");
        let outside = workspace().parent().expect("父目录").join("elsewhere.md");
        assert!(!decide_path(AgentPolicy::ReadOnly, &workspace(), &inside, true).is_allowed());
        assert!(decide_path(AgentPolicy::Workspace, &workspace(), &inside, true).is_allowed());
        assert!(!decide_path(AgentPolicy::Workspace, &workspace(), &outside, true).is_allowed());
        assert!(decide_path(AgentPolicy::Full, &workspace(), &outside, true).is_allowed());
        // 读在任何档位都放行
        assert!(decide_path(AgentPolicy::ReadOnly, &workspace(), &outside, false).is_allowed());
    }
}
