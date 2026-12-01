// 配置写回：保存后重新加载的一致性。

// ── 保存与加载 ──────────────────────────────────────────────

mod save_and_load {
    use super::super::*;

    #[test]
    fn roundtrips_config_to_file() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("test.toml");

        let mut processes = HashMap::new();
        let mut config = minimal_config();
        config.command = "node app.js".to_string();
        processes.insert("web".to_string(), config);

        let original = AppConfig {
            daemon: DaemonConfig {
                api_key: Some("secret".to_string()),
                ..DaemonConfig::default()
            },
            processes,
            nodes: Vec::new(),
            unknown_keys: Vec::new(),
        };

        original.save(&path).unwrap();
        assert!(path.exists(), "保存后文件应存在");

        let loaded = AppConfig::load(&path).unwrap();
        assert_eq!(
            loaded.daemon.api_key,
            Some("secret".to_string()),
            "api_key 应一致"
        );
        assert!(loaded.processes.contains_key("web"), "应包含 'web' 进程");
        assert_eq!(
            loaded.processes["web"].command, "node app.js",
            "command 应一致"
        );
    }

    #[test]
    fn returns_default_when_file_not_found() {
        let config = AppConfig::load(std::path::Path::new("/nonexistent/gugu.toml")).unwrap();
        assert!(config.processes.is_empty(), "加载不存在的文件应返回空配置");
    }

    #[test]
    fn save_preserves_comments_and_layout() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(
            &path,
            r#"# 文件顶注释
[daemon]
log_dir = "logs"  # 日志目录注释

# web 面板说明
[daemon.web]
addr = "127.0.0.1"
port = 9090

# 进程 web 的说明注释
[processes.web]
command = "node server.js"  # 行尾注释
auto_start = true
stdout_log = "logs/web.log"

[processes.gone]
command = "old"
"#,
        )
        .unwrap();

        let mut config = AppConfig::load(&path).unwrap();
        // 改一个字段、删一个进程、加一个进程
        config.processes.get_mut("web").unwrap().restart_delay_secs = 9;
        config.processes.remove("gone");
        config
            .processes
            .insert("fresh".to_string(), minimal_config());

        config.save(&path).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();

        assert!(out.contains("文件顶注释"), "顶层注释应保留");
        assert!(out.contains("日志目录注释"), "daemon 行尾注释应保留");
        assert!(out.contains("web 面板说明"), "web 段落注释应保留");
        assert!(out.contains("进程 web 的说明注释"), "进程表头注释应保留");
        assert!(out.contains("行尾注释"), "进程字段行尾注释应保留");
        assert!(out.contains("restart_delay_secs = 9"), "修改后的值应写回");
        assert!(
            out.contains("processes.fresh") || out.contains("[[processes]]"),
            "新增进程应写入"
        );
        assert!(!out.contains("processes.gone"), "已删除进程应移除");
        assert!(!out.contains("command = \"old\""), "已删除进程内容不应残留");
    }

    /// 给模型加带默认值的新字段之后，旧文件同值保存不该多出这些行。
    #[test]
    fn save_leaves_defaulted_fields_out_of_an_old_file() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(
            &path,
            "[daemon]\nnode_name = \"旧文件\"\n\n[daemon.web]\naddr = \"127.0.0.1\"\nport = 9090\n",
        )
        .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();

        // 磁盘上没有 config_write，加载后取默认值 true；原样保存。
        let config = AppConfig::load(&path).unwrap();
        assert!(config.daemon.web.config_write, "缺省应为开启");
        config.save(&path).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "默认值不该被写进旧文件"
        );
    }

    /// 显式改过的值照常落盘，哪怕它恰好等于模型默认值。
    #[test]
    fn save_writes_a_value_the_user_changed_back_to_default() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(
            &path,
            "[daemon]\n\n[daemon.web]\naddr = \"127.0.0.1\"\nport = 9191\n",
        )
        .unwrap();

        let mut config = AppConfig::load(&path).unwrap();
        config.daemon.web.port = Some(9090);
        config.save(&path).unwrap();

        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("port = 9090"), "{out}");
    }
}

// ── server_addr ──────────────────────────────────────────────
