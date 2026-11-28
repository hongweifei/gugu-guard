// 路径与展示：地址拼接、命令行、相对路径、UNC 前缀与默认配置路径。

mod server_addr {
    use super::super::*;

    #[test]
    fn defaults_to_wildcard_9090() {
        let config = AppConfig::default();
        assert_eq!(
            config.server_addr(),
            "0.0.0.0:9090",
            "默认地址应为 0.0.0.0:9090"
        );
    }

    #[test]
    fn uses_custom_addr_and_port() {
        let toml = r#"
[daemon.web]
addr = "192.168.1.1"
port = 8080
"#;
        let config: AppConfig = toml::from_str(toml).unwrap();
        assert_eq!(
            config.server_addr(),
            "192.168.1.1:8080",
            "应使用自定义地址和端口"
        );
    }
}

// ── full_command ──────────────────────────────────────────────

mod full_command {
    use super::super::*;

    #[test]
    fn joins_command_with_args() {
        let mut config = minimal_config();
        config.args = vec![
            "app.js".to_string(),
            "--port".to_string(),
            "3000".to_string(),
        ];

        assert_eq!(
            config.full_command(),
            "echo app.js --port 3000",
            "应拼接命令和参数"
        );
    }

    #[test]
    fn returns_command_alone_when_no_args() {
        let config = minimal_config();
        assert_eq!(config.full_command(), "echo", "无参数时仅返回命令");
    }
}

// ── runtime_fields_eq ────────────────────────────────────────

mod runtime_fields_eq {
    use super::super::*;

    #[test]
    fn ignores_non_runtime_field_changes() {
        let a = minimal_config();
        let mut b = a.clone();
        b.auto_start = false; // 非运行时字段

        assert!(a.runtime_fields_eq(&b), "非运行时字段变更不应影响相等性");
    }

    #[test]
    fn detects_runtime_field_changes() {
        let a = minimal_config();
        let mut b = a.clone();
        b.command = "python".to_string(); // 运行时字段

        assert!(!a.runtime_fields_eq(&b), "运行时字段变更应被检测");
    }

    #[test]
    fn identical_configs_are_equal() {
        let a = minimal_config();
        let b = a.clone();
        assert!(a.runtime_fields_eq(&b), "相同配置应相等");
    }
}

// ── 路径处理 ──────────────────────────────────────────────

mod normalize_paths {
    use super::super::*;

    #[test]
    fn converts_backslashes_to_forward_slashes() {
        let mut config = minimal_config();
        config.working_dir = Some(PathBuf::from(r"path\to\dir"));
        config.stdout_log = Some(PathBuf::from(r"logs\out.log"));
        config.stderr_log = Some(PathBuf::from(r"logs\err.log"));
        config.normalize_paths();

        assert_eq!(
            config.working_dir.unwrap().to_string_lossy(),
            "path/to/dir",
            "working_dir 反斜杠应转为正斜杠"
        );
        assert_eq!(
            config.stdout_log.unwrap().to_string_lossy(),
            "logs/out.log",
            "stdout_log 反斜杠应转为正斜杠"
        );
    }
}

mod resolve_relative_path {
    use super::super::*;

    #[test]
    fn keeps_absolute_path_unchanged() {
        let base = std::path::Path::new("/base");
        let path = std::path::Path::new("/absolute/path");

        let result = resolve_relative_path(path, base);
        assert_eq!(
            result,
            PathBuf::from("/absolute/path"),
            "绝对路径应保持不变"
        );
    }

    #[test]
    fn joins_relative_path_with_base() {
        let base = std::path::Path::new("/base");
        let path = std::path::Path::new("relative/path");

        let result = resolve_relative_path(path, base);
        assert_eq!(
            result,
            PathBuf::from("/base/relative/path"),
            "相对路径应与 base 拼接"
        );
    }
}

mod strip_unc_prefix {
    use super::super::*;

    #[test]
    fn keeps_regular_path_unchanged() {
        let path = PathBuf::from(r"C:\Users\test");
        let result = strip_unc_prefix(&path);
        assert_eq!(
            result,
            PathBuf::from(r"C:\Users\test"),
            "常规路径应保持不变"
        );
    }

    #[test]
    fn strips_extended_prefix() {
        let path = PathBuf::from(r"\\?\C:\Users\test");
        let result = strip_unc_prefix(&path);
        assert_eq!(result, PathBuf::from(r"C:\Users\test"), r"应去除 \\?\ 前缀");
    }

    #[test]
    fn converts_unc_prefix_to_standard() {
        let path = PathBuf::from(r"\\?\UNC\server\share");
        let result = strip_unc_prefix(&path);
        assert_eq!(
            result,
            PathBuf::from(r"\\server\share"),
            r"应将 \\?\UNC 转为 \\"
        );
    }
}

mod path_to_forward_slashes {
    use super::super::*;

    #[test]
    fn converts_backslashes() {
        let path = PathBuf::from(r"a\b\c.txt");
        assert_eq!(
            path_to_forward_slashes(&path),
            "a/b/c.txt",
            "反斜杠应转为正斜杠"
        );
    }
}

// ── 默认配置路径选择 ──────────────────────────────────────────

mod select_config_path {
    use super::super::*;
    use std::path::Path;

    fn exists_in(files: &[&str]) -> impl Fn(&Path) -> bool {
        let set: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        move |p| set.iter().any(|f| f == p)
    }

    #[test]
    fn prefers_config_next_to_exe() {
        let exe = Path::new("/opt/gugu");
        let cwd = Path::new("/home/user");
        let result = select_config_path(
            Some(exe),
            cwd,
            &exists_in(&["/opt/gugu/gugu.toml", "/home/user/gugu.toml"]),
        );
        assert_eq!(
            result,
            PathBuf::from("/opt/gugu/gugu.toml"),
            "程序同目录存在配置时应优先使用"
        );
    }

    #[test]
    fn falls_back_to_cwd_when_exe_dir_has_no_config() {
        let exe = Path::new("/opt/gugu");
        let cwd = Path::new("/home/user");
        let result = select_config_path(Some(exe), cwd, &exists_in(&["/home/user/gugu.toml"]));
        assert_eq!(
            result,
            PathBuf::from("/home/user/gugu.toml"),
            "程序目录没有配置但当前目录有时应使用当前目录"
        );
    }

    #[test]
    fn defaults_to_exe_dir_when_no_config_exists() {
        let exe = Path::new("/opt/gugu");
        let cwd = Path::new("/home/user");
        let result = select_config_path(Some(exe), cwd, &exists_in(&[]));
        assert_eq!(
            result,
            PathBuf::from("/opt/gugu/gugu.toml"),
            "两处都不存在时应返回程序同目录，让新配置跟着程序走"
        );
    }

    #[test]
    fn uses_cwd_when_exe_dir_unavailable() {
        let cwd = Path::new("/home/user");
        let result = select_config_path(None, cwd, &exists_in(&[]));
        assert_eq!(
            result,
            PathBuf::from("/home/user/gugu.toml"),
            "拿不到程序目录时应退回当前目录"
        );
    }
}
