// TOML 解析：最小配置、全部字段、非法输入与类型错误。

// ── TOML 解析 ──────────────────────────────────────────────

mod parse_config {
    use super::super::*;

    #[test]
    fn parses_minimal_process_config() {
        let toml = r#"
[processes.svc]
command = "echo hello"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert!(config.processes.contains_key("svc"), "应包含 'svc' 进程");
    }

    #[test]
    fn parses_command_field() {
        let toml = r#"
[processes.svc]
command = "echo hello"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert_eq!(
            config.processes["svc"].command, "echo hello",
            "命令字段应正确解析"
        );
    }

    #[test]
    fn provides_default_web_port() {
        let toml = r#"
[processes.svc]
command = "echo hello"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.daemon.web.port, Some(9090), "默认端口应为 9090");
    }

    #[test]
    fn terminal_is_off_by_default_and_parses_when_enabled() {
        let toml = r#"
[processes.svc]
command = "echo hello"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert!(!config.daemon.web.terminal, "内置终端默认必须关闭");

        let toml = r#"
[daemon.web]
terminal = true
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert!(config.daemon.web.terminal, "terminal = true 应被解析");
    }

    #[test]
    fn parses_log_encoding_with_aliases() {
        let toml = r#"
[processes.svc]
command = "echo hello"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert_eq!(
            config.processes["svc"].encoding,
            crate::logs::LogEncoding::Auto,
            "未配置时按 UTF-8 优先、GBK 兜底"
        );

        for (value, expected) in [
            ("utf-8", crate::logs::LogEncoding::Utf8),
            ("utf8", crate::logs::LogEncoding::Utf8),
            ("gbk", crate::logs::LogEncoding::Gbk),
            ("cp936", crate::logs::LogEncoding::Gbk),
        ] {
            let toml =
                format!("[processes.svc]\ncommand = \"echo hello\"\nencoding = \"{value}\"\n");
            let config: AppConfig = toml::from_str(&toml).unwrap();
            assert_eq!(config.processes["svc"].encoding, expected, "{value}");
        }
    }

    #[test]
    fn parses_full_process_config() {
        let toml = r#"
[processes.web]
command = "node"
args = ["app.js", "--port", "3000"]
working_dir = "/app"
auto_start = false
auto_restart = false
max_restarts = 5
restart_delay_secs = 10
stop_timeout_secs = 15
unhealthy_restart = true
depends_on = ["db"]
stdout_log = "logs/web.log"
stderr_log = "logs/web.err"

[processes.web.env]
NODE_ENV = "production"
PORT = "3000"

[processes.web.health_check]
type = "tcp"
port = 3000
interval_secs = 10
timeout_secs = 3
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        let svc = &config.processes["web"];

        assert_eq!(svc.command, "node", "command 应为 'node'");
        assert_eq!(
            svc.args,
            vec!["app.js", "--port", "3000"],
            "args 应正确解析"
        );
        assert!(!svc.auto_start, "auto_start 应为 false");
        assert!(!svc.auto_restart, "auto_restart 应为 false");
        assert_eq!(svc.max_restarts, 5, "max_restarts 应为 5");
        assert_eq!(svc.restart_delay_secs, 10, "restart_delay_secs 应为 10");
        assert_eq!(svc.stop_timeout_secs, 15, "stop_timeout_secs 应为 15");
        assert!(svc.unhealthy_restart, "unhealthy_restart 应为 true");
        assert_eq!(svc.depends_on, vec!["db"], "depends_on 应为 ['db']");
        assert_eq!(
            svc.env.get("NODE_ENV").unwrap(),
            "production",
            "环境变量 NODE_ENV 应为 'production'"
        );

        let hc = svc.health_check.as_ref().expect("应配置健康检查");
        assert_eq!(hc.interval_secs, 10, "interval_secs 应为 10");
        assert_eq!(hc.timeout_secs, 3, "timeout_secs 应为 3");
    }

    #[test]
    fn provides_correct_defaults() {
        let toml = r#"
[processes.svc]
command = "run"
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        let svc = &config.processes["svc"];

        assert!(svc.auto_start, "默认 auto_start 应为 true");
        assert!(svc.auto_restart, "默认 auto_restart 应为 true");
        assert_eq!(svc.max_restarts, 3, "默认 max_restarts 应为 3");
        assert_eq!(svc.restart_delay_secs, 5, "默认 restart_delay_secs 应为 5");
        assert_eq!(svc.stop_timeout_secs, 10, "默认 stop_timeout_secs 应为 10");
        assert!(svc.args.is_empty(), "默认 args 应为空");
        assert!(svc.env.is_empty(), "默认 env 应为空");
        assert!(svc.health_check.is_none(), "默认 health_check 应为 None");
        assert!(!svc.unhealthy_restart, "默认 unhealthy_restart 应为 false");
    }
}
