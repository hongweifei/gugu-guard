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

// ── 上传大小上限 ────────────────────────────────────────────

mod upload_limit {
    use crate::config::{AppConfig, WebConfig};

    #[test]
    fn missing_value_defaults_to_1024_mib() {
        let config: AppConfig = toml::from_str("").expect("空配置");
        assert_eq!(config.daemon.web.max_upload_mb, None);
        assert_eq!(config.daemon.web.max_upload_bytes(), 1024 * 1024 * 1024);
    }

    #[test]
    fn zero_is_legal_and_means_unlimited() {
        let config: AppConfig = toml::from_str("[daemon.web]\nmax_upload_mb = 0\n").unwrap();
        assert_eq!(config.daemon.web.max_upload_bytes(), 0);
        assert!(config.daemon.web.validate().is_ok());
    }

    #[test]
    fn one_mib_converts_to_bytes() {
        let config: AppConfig = toml::from_str("[daemon.web]\nmax_upload_mb = 1\n").unwrap();
        assert_eq!(config.daemon.web.max_upload_bytes(), 1024 * 1024);
    }

    #[test]
    fn beyond_one_tib_blocks_startup() {
        let config: AppConfig = toml::from_str("[daemon.web]\nmax_upload_mb = 1048577\n").unwrap();
        assert!(config.daemon.web.validate().is_err());
        assert!(
            config
                .blocking_problems()
                .iter()
                .any(|problem| problem.contains("max_upload_mb")),
            "{:?}",
            config.blocking_problems()
        );
    }

    #[test]
    fn a_cleared_settings_field_deserializes_to_none() {
        let web: WebConfig =
            serde_json::from_value(serde_json::json!({ "max_upload_mb": null })).unwrap();
        assert_eq!(web.max_upload_mb, None);
        assert_eq!(web.max_upload_bytes(), 1024 * 1024 * 1024);
    }
}
