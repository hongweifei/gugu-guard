// 未知键告警与文件浏览白名单。

mod unknown_keys {
    use super::super::*;
    use crate::tests::support::tempdir;

    fn load(text: &str) -> AppConfig {
        let dir = tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(&path, text).expect("写临时配置");
        AppConfig::load(&path).expect("配置应能加载")
    }

    #[test]
    fn reports_typos_with_path_and_hint() {
        let config = load(
            r#"
[daemon.web]
prot = 9091

[processes.svc]
command = "echo hi"
memory_maxx = "512M"
"#,
        );
        assert_eq!(config.unknown_keys.len(), 2, "{:?}", config.unknown_keys);
        assert!(
            config
                .unknown_keys
                .iter()
                .any(|key| key == "daemon.web.prot（是否想写 port）"),
            "{:?}",
            config.unknown_keys
        );
        assert!(
            config
                .unknown_keys
                .iter()
                .any(|key| key == "processes.svc.memory_maxx（是否想写 memory_max）"),
            "{:?}",
            config.unknown_keys
        );
        // 拼错的键不会被当成已知字段，值也就不会生效
        assert_eq!(config.daemon.web.port, None);
    }

    #[test]
    fn reports_unknown_key_inside_node_array() {
        let config = load(
            r#"
[[nodes]]
name = "web1"
url = "http://127.0.0.1:9091"
urll = "拼错的地址"
"#,
        );
        assert_eq!(
            config.unknown_keys,
            vec!["nodes[0].urll（是否想写 url）".to_string()]
        );
    }

    #[test]
    fn known_fields_and_nested_health_check_are_not_reported() {
        let config = load(
            r#"
[daemon]
node_name = "中心机"
api_key = "k"

[daemon.web]
addr = "127.0.0.1"
port = 19090

[processes.svc]
command = "echo hi"
args = ["a"]
env = { A = "1" }
max_memory_mb = 128
cpu_max = "50%"
memory_max = "512M"
pids_max = "64"
log_format = "auto"
encoding = "utf-8"
listen_ports = [8080]

[processes.svc.health_check]
type = "http"
url = "http://127.0.0.1:8080/health"
interval_secs = 5

[[nodes]]
name = "web1"
url = "http://127.0.0.1:9091"
api_key = "edge"
"#,
        );
        assert!(
            config.unknown_keys.is_empty(),
            "已知键不该被当成未知: {:?}",
            config.unknown_keys
        );
    }

    #[test]
    fn save_does_not_write_the_bookkeeping_field() {
        let config = load(
            r#"
[processes.svc]
command = "echo hi"
typo = 1
"#,
        );
        assert_eq!(config.unknown_keys.len(), 1);
        let text = toml::to_string_pretty(&config).expect("序列化");
        assert!(!text.contains("unknown_keys"), "内部字段不该写回文件");
    }
}

// ── 文件浏览白名单 ────────────────────────────────────────

mod fs_roots {
    use super::super::*;
    use crate::tests::support::tempdir;

    fn load(text: &str) -> AppConfig {
        let dir = tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(&path, text).expect("写临时配置");
        AppConfig::load(&path).expect("配置应能加载")
    }

    #[test]
    fn parses_roots_and_defaults_to_empty() {
        assert!(AppConfig::default().daemon.web.fs_roots.is_empty());
        let config = load(
            r#"
[daemon.web]
fs_roots = ["/srv/apps", "D:/data"]
"#,
        );
        assert_eq!(
            config.daemon.web.fs_roots,
            vec![PathBuf::from("/srv/apps"), PathBuf::from("D:/data")]
        );
    }

    #[test]
    fn rejects_empty_entry() {
        let config = load(
            r#"
[daemon.web]
fs_roots = ["/srv/apps", ""]
"#,
        );
        let err = config.daemon.web.validate().expect_err("空条目应报错");
        assert!(
            err.to_string().contains("fs_roots 第 2 项"),
            "错误应指明第几项: {err}"
        );
    }

    #[test]
    fn rejects_blank_entry() {
        let config = load(
            r#"
[daemon.web]
fs_roots = ["   "]
"#,
        );
        assert!(config.daemon.web.validate().is_err(), "纯空白同样不算目录");
    }

    #[test]
    fn accepts_concrete_entries() {
        let config = load(
            r#"
[daemon.web]
fs_roots = ["/srv/apps"]
"#,
        );
        assert!(config.daemon.web.validate().is_ok());
    }
}
