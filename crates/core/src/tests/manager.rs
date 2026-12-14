use crate::config::*;
use crate::logs::LogQuery;
use crate::manager::{topological_sort, SharedManager};
use std::collections::HashMap;

fn test_config() -> ProcessConfig {
    ProcessConfig {
        command: "echo".to_string(),
        args: Vec::new(),
        working_dir: None,
        env: HashMap::new(),
        auto_start: false,
        auto_restart: true,
        max_restarts: 3,
        restart_delay_secs: 5,
        restart_reset_secs: 60,
        shell: false,
        stop_command: None,
        stop_timeout_secs: 10,
        health_check: None,
        unhealthy_restart: false,
        depends_on: Vec::new(),
        group: None,
        max_memory_mb: None,
        cpu_max: None,
        memory_max: None,
        pids_max: None,
        max_log_size_mb: None,
        stdout_log: None,
        stderr_log: None,
        log_format: Default::default(),
        encoding: Default::default(),
        listen_ports: Vec::new(),
        port_check: true,
        ready_timeout_secs: 60,
        log_alert: None,
    }
}

fn make_proc(name: &str, depends_on: Vec<&str>) -> (String, ProcessConfig) {
    (
        name.to_string(),
        ProcessConfig {
            command: format!("run_{name}"),
            depends_on: depends_on.into_iter().map(String::from).collect(),
            ..test_config()
        },
    )
}

fn spawn_test_manager() -> SharedManager {
    let config = AppConfig::default();
    crate::manager::start(&config, None)
}

/// 一条能活几十秒的命令，用于观察运行中进程的停止与重启。
fn long_running_config() -> ProcessConfig {
    let mut config = test_config();
    config.auto_start = false;
    if cfg!(windows) {
        config.command = "cmd".to_string();
        config.args = vec![
            "/D".to_string(),
            "/C".to_string(),
            "ping -n 30 127.0.0.1 > nul".to_string(),
        ];
    } else {
        config.command = "sh".to_string();
        config.args = vec!["-c".to_string(), "sleep 30".to_string()];
    }
    config
}

fn spawn_test_manager_with_path(dir: &std::path::Path) -> SharedManager {
    let config = AppConfig::default();
    crate::manager::start(&config, Some(dir.join("gugu.toml")))
}

// ── 拓扑排序 ──────────────────────────────────────────────

mod topological_sort {
    use super::*;

    #[test]
    fn returns_all_names_when_no_deps() {
        let mut map = HashMap::new();
        let (k1, v1) = make_proc("a", vec![]);
        let (k2, v2) = make_proc("b", vec![]);
        let (k3, v3) = make_proc("c", vec![]);
        map.insert(k1, v1);
        map.insert(k2, v2);
        map.insert(k3, v3);

        let result = topological_sort(&map).unwrap();
        assert_eq!(result.len(), 3, "应有 3 个进程，实际: {result:?}");
    }

    #[test]
    fn respects_linear_chain_order() {
        let mut map = HashMap::new();
        let (k1, v1) = make_proc("a", vec![]);
        let (k2, v2) = make_proc("b", vec!["a"]);
        let (k3, v3) = make_proc("c", vec!["b"]);
        map.insert(k1, v1);
        map.insert(k2, v2);
        map.insert(k3, v3);

        let result = topological_sort(&map).unwrap();
        assert!(
            result.iter().position(|n| n == "a").unwrap()
                < result.iter().position(|n| n == "b").unwrap(),
            "a 应排在 b 之前，实际顺序: {result:?}"
        );
        assert!(
            result.iter().position(|n| n == "b").unwrap()
                < result.iter().position(|n| n == "c").unwrap(),
            "b 应排在 c 之前，实际顺序: {result:?}"
        );
    }

    #[test]
    fn respects_diamond_dependency_order() {
        let mut map = HashMap::new();
        let (k1, v1) = make_proc("a", vec![]);
        let (k2, v2) = make_proc("b", vec!["a"]);
        let (k3, v3) = make_proc("c", vec!["a"]);
        let (k4, v4) = make_proc("d", vec!["b", "c"]);
        map.insert(k1, v1);
        map.insert(k2, v2);
        map.insert(k3, v3);
        map.insert(k4, v4);

        let result = topological_sort(&map).unwrap();
        let pos = |name: &str| result.iter().position(|n| n == name).unwrap();
        assert!(pos("a") < pos("b"), "a 应在 b 之前");
        assert!(pos("a") < pos("c"), "a 应在 c 之前");
        assert!(pos("b") < pos("d"), "b 应在 d 之前");
        assert!(pos("c") < pos("d"), "c 应在 d 之前");
    }

    #[test]
    fn detects_cycle() {
        let mut map = HashMap::new();
        let (k1, v1) = make_proc("a", vec!["b"]);
        let (k2, v2) = make_proc("b", vec!["c"]);
        let (k3, v3) = make_proc("c", vec!["a"]);
        map.insert(k1, v1);
        map.insert(k2, v2);
        map.insert(k3, v3);

        let err = topological_sort(&map).unwrap_err();
        assert!(
            err.to_string().contains("循环依赖"),
            "应包含循环依赖描述，实际: {err}"
        );
    }

    #[test]
    fn ignores_missing_dependency() {
        let mut map = HashMap::new();
        let (k, v) = make_proc("a", vec!["nonexistent"]);
        map.insert(k, v);

        let result = topological_sort(&map).unwrap();
        assert_eq!(result, vec!["a"]);
    }

    #[test]
    fn detects_self_cycle() {
        let mut map = HashMap::new();
        let (k, v) = make_proc("a", vec!["a"]);
        map.insert(k, v);

        assert!(topological_sort(&map).is_err(), "自依赖应被视为循环");
    }

    #[test]
    fn returns_empty_for_empty_input() {
        let map: HashMap<String, ProcessConfig> = HashMap::new();
        let result = topological_sort(&map).unwrap();
        assert!(result.is_empty(), "空输入应返回空结果");
    }
}

// ── Actor 进程操作 ──────────────────────────────────────────

mod start_process {
    use super::*;

    #[tokio::test]
    async fn returns_error_when_not_found() {
        let mgr = spawn_test_manager();
        let err = mgr.start_process("nonexistent").await.unwrap_err();
        assert!(
            err.to_string().contains("nonexistent"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

mod stop_process {
    use super::*;

    #[tokio::test]
    async fn returns_error_when_not_found() {
        let mgr = spawn_test_manager();
        let err = mgr.stop_process("nonexistent").await.unwrap_err();
        assert!(
            err.to_string().contains("nonexistent"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

mod restart_process {
    use super::*;

    #[tokio::test]
    async fn returns_error_when_not_found() {
        let mgr = spawn_test_manager();
        let err = mgr.restart_process("nonexistent").await.unwrap_err();
        assert!(
            err.to_string().contains("nonexistent"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

mod add_process {
    use super::*;

    #[tokio::test]
    async fn succeeds_with_valid_config() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());

        mgr.add_process("test".to_string(), test_config(), false)
            .await
            .unwrap();
        let info = mgr.get_process_info("test");
        assert!(info.is_some(), "添加后应能查询到进程 'test'");
    }

    #[tokio::test]
    async fn returns_error_on_duplicate_name() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("test".to_string(), test_config(), false)
            .await
            .unwrap();

        let err = mgr
            .add_process("test".to_string(), test_config(), false)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("已存在"),
            "重复添加应报错已存在，实际: {err}"
        );
    }

    #[tokio::test]
    async fn returns_error_on_empty_command() {
        let mgr = spawn_test_manager();
        let mut pc = test_config();
        pc.command = "   ".to_string();

        let err = mgr
            .add_process("bad".to_string(), pc, false)
            .await
            .unwrap_err();
        assert!(!err.to_string().is_empty(), "空命令应返回有意义的错误信息");
    }

    #[tokio::test]
    async fn rejects_names_that_cannot_be_addressed_by_url() {
        let mgr = spawn_test_manager();
        for name in ["a/b", "a\\b", " ", ".."] {
            let err = mgr
                .add_process(name.to_string(), test_config(), false)
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("进程名"),
                "{name:?} 应在添加前被拒绝，实际: {err}"
            );
        }
        assert!(mgr.list_processes().is_empty());
    }
}

mod remove_process {
    use super::*;

    #[tokio::test]
    async fn succeeds_and_removes_from_snapshot() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("test".to_string(), test_config(), false)
            .await
            .unwrap();

        mgr.remove_process("test").await.unwrap();
        assert!(mgr.get_process_info("test").is_none(), "移除后不应再查询到");
    }

    #[tokio::test]
    async fn returns_error_when_not_found() {
        let mgr = spawn_test_manager();
        let err = mgr.remove_process("nonexistent").await.unwrap_err();
        assert!(
            err.to_string().contains("nonexistent"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

// ── Actor 快照读取 ──────────────────────────────────────────

mod list_processes {
    use super::*;

    #[tokio::test]
    async fn returns_all_added_processes() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());

        for name in &["a", "b", "c"] {
            mgr.add_process(name.to_string(), test_config(), false)
                .await
                .unwrap();
        }

        let list = mgr.list_processes();
        assert_eq!(list.len(), 3, "应有 3 个进程，实际: {}", list.len());
    }
}

mod all_process_names {
    use super::*;

    #[tokio::test]
    async fn returns_names_of_all_processes() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("x".to_string(), test_config(), false)
            .await
            .unwrap();
        mgr.add_process("y".to_string(), test_config(), false)
            .await
            .unwrap();

        let names = mgr.all_process_names();
        assert_eq!(names.len(), 2, "应有 2 个进程名");
        assert!(names.contains(&"x".to_string()), "应包含 'x'");
        assert!(names.contains(&"y".to_string()), "应包含 'y'");
    }
}

mod snapshot {
    use super::*;

    #[tokio::test]
    async fn reflects_added_process() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        assert!(mgr.list_processes().is_empty(), "初始应为空");

        mgr.add_process("snap".to_string(), test_config(), false)
            .await
            .unwrap();

        let list = mgr.list_processes();
        assert_eq!(list.len(), 1, "添加后应有 1 个进程");
        assert_eq!(list[0].name, "snap", "进程名应为 'snap'");
    }

    #[tokio::test]
    async fn reflects_removed_process() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("rm".to_string(), test_config(), false)
            .await
            .unwrap();
        assert!(mgr.get_process_info("rm").is_some());

        mgr.remove_process("rm").await.unwrap();
        assert!(mgr.get_process_info("rm").is_none(), "移除后快照应为 None");
        assert!(mgr.list_processes().is_empty(), "移除后列表应为空");
    }
}

// ── Actor 配置与日志 ──────────────────────────────────────────

mod get_process_config {
    use super::*;

    #[tokio::test]
    async fn returns_config_for_existing_process() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        let mut cfg = test_config();
        cfg.command = "python".to_string();
        mgr.add_process("cfg".to_string(), cfg, false)
            .await
            .unwrap();

        let fetched = mgr.get_process_config("cfg").await.unwrap().unwrap();
        assert_eq!(fetched.command, "python", "命令应为 'python'");
    }

    #[tokio::test]
    async fn returns_none_for_missing_process() {
        let mgr = spawn_test_manager();
        let result = mgr.get_process_config("missing").await.unwrap();
        assert!(result.is_none(), "不存在的进程应返回 None");
    }

    #[tokio::test]
    async fn returns_declared_paths_and_all_fields() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(
            &path,
            r#"
[daemon]
log_dir = "logs"

[processes.web]
command = "node"
args = ["app.js"]
auto_start = false
stdout_log = "logs/web.log"
max_log_size_mb = 10
depends_on = ["db"]

[processes.web.health_check]
type = "tcp"
port = 8080
fail_threshold = 5
"#,
        )
        .unwrap();
        let config = AppConfig::load(&path).unwrap();
        let mgr = crate::manager::start(&config, Some(path));
        let cfg = mgr
            .get_process_config("web")
            .await
            .unwrap()
            .expect("应存在");
        assert_eq!(
            cfg.stdout_log
                .as_ref()
                .map(|p| p.to_string_lossy().replace('\\', "/")),
            Some("logs/web.log".to_string()),
            "应返回配置文件里的声明式相对路径，而非解析后的绝对路径"
        );
        let s = serde_json::to_string(&cfg).unwrap();
        let abs = dir.path().display().to_string().replace('\\', "/");
        assert!(!s.contains(&abs), "返回的配置不应泄漏本机绝对路径");
        assert_eq!(cfg.max_log_size_mb, Some(10), "max_log_size_mb 应完整返回");
        assert_eq!(
            cfg.depends_on,
            vec!["db".to_string()],
            "depends_on 应完整返回"
        );
        assert_eq!(
            cfg.health_check.as_ref().unwrap().fail_threshold,
            5,
            "fail_threshold 应完整返回"
        );
        mgr.shutdown();
    }
}

mod clear_process_logs {
    use super::*;

    #[tokio::test]
    async fn succeeds_for_existing_process() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("logs".to_string(), test_config(), false)
            .await
            .unwrap();

        mgr.clear_process_logs("logs").await.unwrap();
    }

    #[tokio::test]
    async fn returns_error_for_nonexistent() {
        let mgr = spawn_test_manager();
        let err = mgr.clear_process_logs("nonexistent").await.unwrap_err();
        assert!(
            err.to_string().contains("nonexistent"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

mod get_process_logs {
    use super::*;

    #[tokio::test]
    async fn returns_error_for_nonexistent() {
        let mgr = spawn_test_manager();
        let err = mgr
            .get_process_logs("nope", LogQuery::default())
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("nope"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

mod subscribe_process_logs {
    use super::*;

    #[tokio::test]
    async fn returns_error_for_nonexistent() {
        let mgr = spawn_test_manager();
        let err = mgr.subscribe_process_logs("nope").await.unwrap_err();
        assert!(
            err.to_string().contains("nope"),
            "错误应包含进程名，实际: {err}"
        );
    }
}

mod check_process_health {
    use super::*;

    #[tokio::test]
    async fn returns_error_when_no_health_config() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("svc".to_string(), test_config(), false)
            .await
            .unwrap();

        let err = mgr.check_process_health("svc").await.unwrap_err();
        assert!(
            err.to_string().contains("健康检查"),
            "应提及未配置健康检查，实际: {err}"
        );
    }
}

mod reload_from_file {
    use super::*;

    #[tokio::test]
    async fn returns_error_when_no_config_path() {
        let mgr = spawn_test_manager();
        let err = mgr.reload_from_file().await.unwrap_err();
        assert!(
            !err.to_string().is_empty(),
            "无配置路径时应返回有意义的错误"
        );
    }

    /// 磁盘配置起不来时不要应用一半：原实现边解析边替换，
    /// 坏条目被跳过、循环依赖按随机顺序启动。
    #[tokio::test]
    async fn refuses_a_broken_file_without_touching_runtime_state() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        let mgr = crate::manager::start(&AppConfig::default(), Some(path.clone()));
        mgr.add_process("keep".to_string(), test_config(), false)
            .await
            .unwrap();

        std::fs::write(
            &path,
            "[processes.keep]\ncommand = \"echo keep\"\nauto_start = false\n\n[processes.bad]\ncommand = \"  \"\nauto_start = false\n",
        )
        .unwrap();
        let err = mgr.reload_from_file().await.unwrap_err();
        assert!(err.to_string().contains("未应用"), "{err}");
        assert!(mgr.get_process_info("keep").is_some(), "旧进程表应保持不变");
        assert!(mgr.get_process_info("bad").is_none(), "坏配置不该被应用");
    }

    #[tokio::test]
    async fn reloads_processes_from_file() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("orig".to_string(), test_config(), false)
            .await
            .unwrap();

        let new_toml = r#"
[processes.fresh]
command = "echo fresh"
auto_start = false
"#;
        let config_path = dir.path().join("gugu.toml");
        std::fs::write(&config_path, new_toml).unwrap();

        mgr.reload_from_file().await.unwrap();
        assert!(mgr.get_process_info("orig").is_none(), "旧进程应被移除");
        assert!(mgr.get_process_info("fresh").is_some(), "新进程应被添加");
    }
}

mod reload_config {
    use super::*;

    #[tokio::test]
    async fn replaces_all_processes() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("old".to_string(), test_config(), false)
            .await
            .unwrap();

        let mut new_config = AppConfig::default();
        let mut cfg = test_config();
        cfg.command = "new_cmd".to_string();
        new_config.processes.insert("new_svc".to_string(), cfg);

        mgr.reload_config(&new_config).await.unwrap();
        assert!(mgr.get_process_info("old").is_none(), "旧进程应被移除");
        assert!(mgr.get_process_info("new_svc").is_some(), "新进程应被添加");
    }
}

mod update_process {
    use super::*;

    #[tokio::test]
    async fn updates_config_for_existing_process() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("upd".to_string(), test_config(), false)
            .await
            .unwrap();

        let mut new_cfg = test_config();
        new_cfg.command = "updated_cmd".to_string();
        mgr.update_process("upd", new_cfg, None, false)
            .await
            .unwrap();

        let info = mgr.get_process_info("upd").unwrap();
        assert_eq!(info.command, "updated_cmd", "命令应已更新");
    }

    #[tokio::test]
    async fn returns_error_for_nonexistent() {
        let mgr = spawn_test_manager();
        let err = mgr
            .update_process("nope", test_config(), None, false)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("nope"),
            "错误应包含进程名，实际: {err}"
        );
    }

    #[tokio::test]
    async fn renames_process() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("old_name".to_string(), test_config(), false)
            .await
            .unwrap();

        mgr.update_process(
            "old_name",
            test_config(),
            Some("new_name".to_string()),
            false,
        )
        .await
        .unwrap();

        assert!(mgr.get_process_info("old_name").is_none(), "旧名应不存在");
        assert!(mgr.get_process_info("new_name").is_some(), "新名应存在");
    }

    #[tokio::test]
    async fn rejects_rename_to_existing_name() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("a".to_string(), test_config(), false)
            .await
            .unwrap();
        mgr.add_process("b".to_string(), test_config(), false)
            .await
            .unwrap();

        let err = mgr
            .update_process("a", test_config(), Some("b".to_string()), false)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("已存在"),
            "应报已存在，实际: {err}"
        );
    }

    /// 改名冲突要在改配置之前发现：旧实现先 `set_config` 再报错，
    /// 失败请求却把进程配置改掉了（且只存在内存里，没有落盘）。
    #[tokio::test]
    async fn failed_rename_leaves_the_original_config_alone() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        let mut original = test_config();
        original.command = "origin".into();
        mgr.add_process("a".to_string(), original, false)
            .await
            .unwrap();
        mgr.add_process("b".to_string(), test_config(), false)
            .await
            .unwrap();

        let mut changed = test_config();
        changed.command = "changed".into();
        let err = mgr
            .update_process("a", changed, Some("b".to_string()), false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("已存在"), "{err}");

        let saved = mgr
            .get_process_config("a")
            .await
            .unwrap()
            .expect("a 应仍在");
        assert_eq!(saved.command, "origin", "失败的更新不得改动原配置");
    }

    #[tokio::test]
    async fn rejects_rename_to_an_invalid_name() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("a".to_string(), test_config(), false)
            .await
            .unwrap();

        let err = mgr
            .update_process("a", test_config(), Some("x/y".to_string()), false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("进程名"), "{err}");
        assert!(mgr.get_process_info("a").is_some(), "原名应保持不变");
    }

    /// 更新运行中的进程时，新命令起不来必须报错：旧实现 `let _ = start()`
    /// 把失败吞掉，接口仍回「进程已更新」，进程却停在停止状态。
    #[tokio::test]
    async fn reports_when_the_restarted_process_cannot_start() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        let mut config = AppConfig::default();
        config
            .processes
            .insert("svc".to_string(), long_running_config());
        config.save(&path).unwrap();
        let mgr = crate::manager::start(&config, Some(path.clone()));

        mgr.start_process("svc").await.unwrap();

        let mut broken = long_running_config();
        broken.command = "gugu-command-that-does-not-exist-9f2c".into();
        broken.args.clear();
        let err = mgr
            .update_process("svc", broken, None, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("启动进程"), "{err}");

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(
            saved.contains("gugu-command-that-does-not-exist-9f2c"),
            "启动失败时新配置也应已落盘，重启修复后即可生效：\n{saved}"
        );
        let info = mgr.get_process_info("svc").expect("进程仍在进程表里");
        assert_eq!(
            info.command, "gugu-command-that-does-not-exist-9f2c",
            "运行态应反映新的配置"
        );
        mgr.shutdown();
    }
}

mod shutdown {
    use super::*;

    #[tokio::test]
    async fn stops_actor_and_rejects_subsequent_commands() {
        let dir = crate::tests::support::tempdir();
        let mgr = spawn_test_manager_with_path(dir.path());
        mgr.add_process("svc".to_string(), test_config(), false)
            .await
            .unwrap();
        assert!(mgr.get_process_info("svc").is_some());

        mgr.shutdown();

        let err = mgr.start_process("svc").await.unwrap_err();
        assert!(
            err.to_string().contains("进程管理器"),
            "关闭后应拒绝命令，实际: {err}"
        );
    }
}

// ── 配置回写保真 ──────────────────────────────────────────────

mod save_fidelity {
    use super::*;

    #[tokio::test]
    async fn add_process_preserves_comments_and_relative_paths() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("gugu.toml");
        std::fs::write(
            &path,
            r#"# 顶部注释
[daemon]
log_dir = "logs"  # 目录注释

[processes.web]
command = "ping"
args = ["127.0.0.1", "-n", "2"]
auto_start = false
stdout_log = "logs/web.log"  # 日志路径注释
"#,
        )
        .unwrap();

        let config = AppConfig::load(&path).unwrap();
        let mgr = crate::manager::start(&config, Some(path.clone()));
        mgr.add_process("job".to_string(), test_config(), false)
            .await
            .unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("顶部注释"), "文件注释应保留");
        assert!(saved.contains("日志路径注释"), "进程字段注释应保留");
        assert!(
            saved.contains("\"logs/web.log\""),
            "相对日志路径应保持相对，不应被回写成绝对路径，实际:\n{saved}"
        );
        let abs_dir = dir.path().display().to_string().replace('\\', "/");
        assert!(!saved.contains(&abs_dir), "不应把本机绝对路径写进配置");
        mgr.shutdown();
    }
}

// ── 历史日志检索 ──────────────────────────────────────────

mod search_process_logs {
    use super::*;
    use crate::logs::LogLevel;

    fn manager_with_stdout_log(path: std::path::PathBuf) -> SharedManager {
        let mut config = AppConfig::default();
        let mut cfg = test_config();
        cfg.auto_start = false;
        cfg.stdout_log = Some(path);
        config.processes.insert("app".to_string(), cfg);
        crate::manager::start(&config, None)
    }

    #[tokio::test]
    async fn requires_configured_log_files() {
        let mgr = spawn_test_manager();
        mgr.add_process("plain".to_string(), test_config(), false)
            .await
            .unwrap();
        let err = mgr
            .search_process_logs("plain", LogQuery::default(), 4096)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("stdout_log"),
            "应说明缺少日志文件配置，实际: {err}"
        );
        mgr.shutdown();
    }

    #[tokio::test]
    async fn scans_configured_file_and_filters_by_level() {
        let dir = crate::tests::support::tempdir();
        let path = dir.path().join("out.log");
        std::fs::write(
            &path,
            "{\"level\":\"info\",\"msg\":\"start\"}\n{\"level\":\"error\",\"msg\":\"boom\"}\n",
        )
        .unwrap();
        let mgr = manager_with_stdout_log(path);

        let report = mgr
            .search_process_logs(
                "app",
                LogQuery {
                    min_level: Some(LogLevel::Error),
                    ..Default::default()
                },
                4096,
            )
            .await
            .unwrap();

        assert_eq!(report.matched, 1, "只有 error 那条符合级别条件");
        assert_eq!(report.hits.len(), 1);
        assert_eq!(
            report.hits[0]
                .parsed
                .as_ref()
                .and_then(|p| p.message.as_deref()),
            Some("boom")
        );
        assert_eq!(report.files.len(), 1, "应报告扫描到的文件");
        mgr.shutdown();
    }
}
