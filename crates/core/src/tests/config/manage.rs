// 配置整体管理：聚合校验、原文写回与「哪些改动要重启」的判定。

use super::*;
use crate::tests::support::tempdir;

#[test]
fn problems_gather_every_section() {
    let mut config = AppConfig::default();
    config.daemon.web.fs_roots = vec![PathBuf::new()];
    config.daemon.agent.enabled = true;
    config.processes.insert("web".into(), minimal_config());
    config.processes.get_mut("web").expect("刚插入").command = "  ".into();
    config.unknown_keys = vec!["processes.web.memory_maxx".into()];

    let problems = config.problems();
    let text = problems.join("\n");
    assert!(text.contains("memory_maxx"), "{problems:?}");
    assert!(text.contains("daemon.web.fs_roots"), "{problems:?}");
    assert!(text.contains("没有定义任何 agent"), "{problems:?}");
    assert!(text.contains("processes.web"), "{problems:?}");
}

/// 未知键只是被忽略，启动与 `gugu check` 都不拦；保存与重启不能因此被锁死。
#[test]
fn unknown_keys_are_warnings_not_blockers() {
    let config = AppConfig {
        unknown_keys: vec!["daemon.web.prot".into()],
        ..AppConfig::default()
    };
    assert_eq!(config.problems().len(), 1);
    assert!(
        config.blocking_problems().is_empty(),
        "{:?}",
        config.blocking_problems()
    );
}

#[test]
fn invalid_process_names_are_rejected() {
    for name in ["", "   ", " a", "a ", "a/b", "a\\b", ".", "..", "a\tb"] {
        assert!(
            crate::config::validate_process_name(name).is_err(),
            "{name:?} 应被拒绝"
        );
    }
    for name in ["web", "服务-1", "api.v2", "worker_1"] {
        assert!(
            crate::config::validate_process_name(name).is_ok(),
            "{name:?} 应通过"
        );
    }

    let mut config = AppConfig::default();
    config.processes.insert("a/b".into(), minimal_config());
    let problems = config.blocking_problems();
    assert!(
        problems.iter().any(|problem| problem.contains("a/b")),
        "{problems:?}"
    );
}

#[test]
fn problems_report_a_dependency_cycle() {
    let mut config = AppConfig::default();
    let mut first = minimal_config();
    first.depends_on = vec!["second".into()];
    let mut second = minimal_config();
    second.depends_on = vec!["first".into()];
    config.processes.insert("first".into(), first);
    config.processes.insert("second".into(), second);

    let problems = config.problems();
    assert!(
        problems.iter().any(|problem| problem.contains("依赖")),
        "{problems:?}"
    );
}

#[test]
fn write_raw_keeps_comments_and_leaves_a_backup() {
    let dir = tempdir();
    let path = dir.path().join("gugu.toml");
    std::fs::write(&path, "# 原始说明\n[daemon]\nnode_name = \"旧名\"\n").expect("写初稿");

    let raw = "# 顶部说明\n[daemon]\n# 节点名保留\nnode_name = \"新名\"\n";
    let config = AppConfig::write_raw(&path, raw).expect("原文应被接受");

    assert_eq!(config.daemon.node_name.as_deref(), Some("新名"));
    assert_eq!(std::fs::read_to_string(&path).expect("读回"), raw);
    let backup = std::fs::read_to_string(dir.path().join("gugu.toml.bak")).expect("应有备份");
    assert!(backup.contains("旧名"), "{backup}");
}

#[test]
fn write_raw_refuses_text_that_does_not_parse() {
    let dir = tempdir();
    let path = dir.path().join("gugu.toml");
    std::fs::write(&path, "[daemon]\nnode_name = \"原值\"\n").expect("写初稿");

    let error = AppConfig::write_raw(&path, "[daemon\n").expect_err("坏文本应被拒绝");
    assert!(error.to_string().contains("解析配置失败"), "{error}");
    assert!(
        std::fs::read_to_string(&path)
            .expect("读回")
            .contains("原值"),
        "解析失败时不得改动原文件"
    );
}

#[test]
fn restart_fields_report_only_the_changed_sections() {
    let running = AppConfig::default();
    assert!(running.restart_fields(&running).is_empty());

    let mut next = running.clone();
    next.daemon.web.port = Some(9191);
    next.daemon.agent.enabled = true;
    assert_eq!(
        next.restart_fields(&running),
        ["daemon.web", "daemon.agent"]
    );

    let mut processes_only = running.clone();
    processes_only
        .processes
        .insert("web".into(), minimal_config());
    processes_only.daemon.webhook_url = Some("https://example.test/hook".into());
    assert!(
        processes_only.restart_fields(&running).is_empty(),
        "进程表与通知目标走热重载，不该要求重启"
    );
}
