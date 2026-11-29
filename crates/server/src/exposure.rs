//! 启动门槛：WebUI 上任何能改动系统的开关，对外监听都必须配 API Key。
//!
//! 四个开关（终端、文件写、Web 服务器写、数据库写）的判断条件完全一致，只是提示语里
//! 要说明是哪个开关、被滥用的后果是什么。条件与文案都只在这里维护一份。

use std::net::IpAddr;

/// 受门槛约束的能力。
#[derive(Clone, Copy, Debug)]
pub enum Surface {
    /// WebUI 内置终端。
    Terminal,
    /// 文件管理写权限。
    FsWrite,
    /// Web 服务器配置写权限。
    WebstackWrite,
    /// 数据库写权限：改配置、执行写语句、恢复与删除备份。
    DbstackWrite,
    /// 外部 agent 在节点上执行命令。
    AgentTerminal,
}

impl Surface {
    /// 配置里的开关名，同时用于提示语。
    fn switch(self) -> &'static str {
        match self {
            Surface::Terminal => "daemon.web.terminal",
            Surface::FsWrite => "daemon.web.fs_write",
            Surface::WebstackWrite => "daemon.webstack.write",
            Surface::DbstackWrite => "daemon.dbstack.write",
            Surface::AgentTerminal => "daemon.agent.enabled",
        }
    }

    /// 开关打开意味着什么。
    fn consequence(self) -> &'static str {
        match self {
            Surface::Terminal => "终端等于把 shell 交给任何能访问面板的人",
            Surface::FsWrite => "写权限等于把文件系统交给任何能访问面板的人",
            Surface::WebstackWrite => {
                "写权限等于让能访问面板的人修改 nginx / Caddy 的配置并触发热载"
            }
            Surface::DbstackWrite => {
                "写权限等于让能访问面板的人执行写语句、用备份覆盖数据库并修改数据库配置"
            }
            Surface::AgentTerminal => {
                "agent 会在节点上执行命令并改写文件，模型与提示词来自外部 agent 进程"
            }
        }
    }
}

/// 开启 `enabled` 的能力、监听非回环地址、又没有 API Key 时拒绝启动。
///
/// # Errors
/// 返回人类可读的拒绝原因，调用方直接把它作为启动失败信息。
pub fn check(
    addr: IpAddr,
    api_key: Option<&str>,
    enabled: bool,
    surface: Surface,
) -> Result<(), String> {
    let has_key = api_key.is_some_and(|key| !key.trim().is_empty());
    if !enabled || addr.is_loopback() || has_key {
        return Ok(());
    }
    let switch = surface.switch();
    Err(format!(
        "已开启 {switch} 对应的能力，但监听地址 {addr} 不是回环地址且未配置 API Key。\
         {}：请配置 daemon.api_key（或 GUGU_API_KEY），或只监听 127.0.0.1，\
         或把 {switch} 设为 false。",
        surface.consequence()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("合法地址")
    }

    #[test]
    fn loopback_or_disabled_always_passes() {
        for addr in ["127.0.0.1", "127.0.0.2", "::1"] {
            assert!(
                check(ip(addr), None, true, Surface::Terminal).is_ok(),
                "{addr}"
            );
        }
        assert!(check(ip("0.0.0.0"), None, false, Surface::FsWrite).is_ok());
    }

    #[test]
    fn public_bind_needs_a_non_blank_key() {
        for addr in ["0.0.0.0", "192.168.1.10", "::"] {
            let error = check(ip(addr), None, true, Surface::WebstackWrite).expect_err("应拒绝");
            assert!(error.contains("webstack.write"), "{error}");
            assert!(error.contains("api_key"), "{error}");
            let error = check(ip(addr), Some("   "), true, Surface::FsWrite).expect_err("空白不算");
            assert!(error.contains("fs_write"), "{error}");
            assert!(check(ip(addr), Some("secret"), true, Surface::Terminal).is_ok());
        }
    }

    /// 每个开关都在提示语里点名，运维照着就能改对配置。
    #[test]
    fn message_names_the_switch_at_hand() {
        let cases = [
            (Surface::Terminal, "daemon.web.terminal"),
            (Surface::FsWrite, "daemon.web.fs_write"),
            (Surface::WebstackWrite, "daemon.webstack.write"),
            (Surface::DbstackWrite, "daemon.dbstack.write"),
            (Surface::AgentTerminal, "daemon.agent.enabled"),
        ];
        for (surface, switch) in cases {
            let error = check(ip("0.0.0.0"), None, true, surface).expect_err("应拒绝");
            assert!(error.contains(switch), "{error}");
        }
    }
}
