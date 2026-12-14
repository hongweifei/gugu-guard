// 字段校验与守护语义字段的默认值。

// ── 配置验证 ──────────────────────────────────────────────

use super::*;

#[test]
fn rejects_empty_command() {
    let mut config = minimal_config();
    config.command = String::new();

    let err = config.validate().unwrap_err();
    assert!(!err.to_string().is_empty(), "空命令应返回有意义的错误信息");
}

#[test]
fn rejects_tcp_health_check_with_port_zero() {
    let mut config = minimal_config();
    config.health_check = Some(HealthCheckConfig {
        check_type: HealthCheckType::Tcp {
            host: None,
            port: 0,
        },
        interval_secs: 10,
        timeout_secs: 3,
        fail_threshold: 3,
    });

    assert!(
        config.validate().is_err(),
        "TCP 健康检查端口为 0 应验证失败"
    );
}

#[test]
fn rejects_http_health_check_with_empty_url() {
    let mut config = minimal_config();
    config.health_check = Some(HealthCheckConfig {
        check_type: HealthCheckType::Http {
            url: "  ".to_string(),
        },
        interval_secs: 10,
        timeout_secs: 3,
        fail_threshold: 3,
    });

    assert!(
        config.validate().is_err(),
        "HTTP 健康检查 URL 为空白应验证失败"
    );
}

#[test]
fn rejects_health_check_with_zero_interval() {
    let mut config = minimal_config();
    config.health_check = Some(HealthCheckConfig {
        check_type: HealthCheckType::Tcp {
            host: None,
            port: 8080,
        },
        interval_secs: 0,
        timeout_secs: 3,
        fail_threshold: 3,
    });

    assert!(config.validate().is_err(), "健康检查间隔为 0 应验证失败");
}

#[test]
fn rejects_health_check_with_zero_timeout() {
    let mut config = minimal_config();
    config.health_check = Some(HealthCheckConfig {
        check_type: HealthCheckType::Tcp {
            host: None,
            port: 8080,
        },
        interval_secs: 10,
        timeout_secs: 0,
        fail_threshold: 3,
    });

    assert!(config.validate().is_err(), "健康检查超时为 0 应验证失败");
}

#[test]
fn accepts_valid_config_with_health_check() {
    let mut config = minimal_config();
    config.health_check = Some(HealthCheckConfig {
        check_type: HealthCheckType::Tcp {
            host: Some("localhost".to_string()),
            port: 8080,
        },
        interval_secs: 10,
        timeout_secs: 3,
        fail_threshold: 3,
    });

    assert!(config.validate().is_ok(), "有效配置应通过验证");
}

#[test]
fn rejects_health_check_with_zero_fail_threshold() {
    let mut config = minimal_config();
    config.health_check = Some(HealthCheckConfig {
        check_type: HealthCheckType::Tcp {
            host: None,
            port: 8080,
        },
        interval_secs: 10,
        timeout_secs: 3,
        fail_threshold: 0,
    });
    assert!(config.validate().is_err(), "失败判定阈值为 0 应验证失败");
}

// ── 监听与跨域来源 ──────────────────────────────────────────

mod web_validate {
    use crate::config::WebConfig;

    #[test]
    fn rejects_port_zero_and_empty_addr() {
        let port_zero = WebConfig {
            port: Some(0),
            ..WebConfig::default()
        };
        assert!(port_zero.validate().is_err(), "端口 0 无法按配置访问");

        let empty_addr = WebConfig {
            addr: Some("  ".into()),
            ..WebConfig::default()
        };
        assert!(empty_addr.validate().is_err(), "空地址应被拒绝");
    }

    #[test]
    fn rejects_invalid_cors_origins() {
        for origin in [
            "",
            "  ",
            "*",
            "example.com",
            "https://",
            "https://a b",
            "https://panel.example.com/",
            "https://panel.example.com/app",
            " https://panel.example.com",
            "HTTPS://panel.example.com",
        ] {
            let web = WebConfig {
                cors_origins: vec![origin.to_string()],
                ..WebConfig::default()
            };
            assert!(
                web.validate().is_err(),
                "{origin:?} 应在保存前被拒绝；`*` 还会让 CorsLayer 在启动时 panic"
            );
        }
    }

    #[test]
    fn accepts_http_origins() {
        let web = WebConfig {
            cors_origins: vec![
                "http://localhost:3000".into(),
                "https://panel.example.com:8443".into(),
                "null".into(),
            ],
            ..WebConfig::default()
        };
        assert!(web.validate().is_ok(), "{:?}", web.validate());
    }
}

// ── 守护语义新字段的默认值 ────────────────────────────────────

mod guard_field_defaults {
    use super::super::*;

    #[test]
    fn defaults_for_new_guard_fields() {
        let toml_src = r#"
[processes.svc]
command = "echo hi"

[processes.svc.health_check]
type = "tcp"
port = 8080
"#;
        let config: AppConfig = toml::from_str(toml_src).unwrap();
        let svc = &config.processes["svc"];
        assert_eq!(svc.restart_reset_secs, 60, "重启计数衰减窗口默认 60 秒");
        assert!(!svc.shell, "默认直接启动，不经 shell");
        assert_eq!(
            svc.health_check.as_ref().unwrap().fail_threshold,
            3,
            "健康检查失败判定阈值默认 3"
        );
    }
}
