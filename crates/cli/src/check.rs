//! `gugu check`：只校验配置文件，不启动、不修改任何东西。
//!
//! 覆盖：TOML 能否解析 → 每个进程字段是否合法 → 依赖是否存在环 → 有无被忽略的未知键，
//! 并打印相对路径的解析基准（绿色部署体检）。

use anyhow::Result;
use gugu_core::config::AppConfig;
use std::path::Path;

pub(crate) fn run(config_path: &Path) -> Result<()> {
    let display_path = gugu_core::config::canonicalize_clean(config_path);
    println!("配置文件: {}", display_path.display());

    if !config_path.exists() {
        println!("  状态: 不存在");
        println!("  说明: 守护进程首次运行时会在此位置自动生成模板；本次按默认空配置校验。");
        return Ok(());
    }

    // 解析失败（TOML 语法错、类型不匹配）直接冒泡 → 非零退出
    let config = AppConfig::load(config_path)?;

    let config_dir = config_path
        .parent()
        .map(gugu_core::config::canonicalize_clean)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    println!("  相对路径基准: {}", config_dir.display());
    println!("  进程数: {}", config.processes.len());

    let mut problems = 0usize;

    let mut names: Vec<&String> = config.processes.keys().collect();
    names.sort();
    for name in names {
        let pc = &config.processes[name];
        match pc.validate() {
            Ok(()) => {
                let mut detail = pc.full_command();
                if let Some(dir) = &pc.working_dir {
                    detail.push_str(&format!("  [cwd: {}]", dir.display()));
                }
                println!("  ✓ {name}  {detail}");
            }
            Err(e) => {
                println!("  ✗ {name}  {e}");
                problems += 1;
            }
        }
    }

    match gugu_core::manager::topological_sort(&config.processes) {
        Ok(order) if !order.is_empty() => println!("  依赖顺序: {}", order.join(" → ")),
        Ok(_) => {}
        Err(e) => {
            println!("  ✗ 依赖: {e}");
            problems += 1;
        }
    }

    println!("  从节点数: {}", config.nodes.len());
    for node in &config.nodes {
        match node.validate() {
            Ok(()) => println!(
                "  ✓ 节点 {}  {}  [{}]",
                node.name,
                node.base_url(),
                node.display_name()
            ),
            Err(e) => {
                println!("  ✗ 节点 {}  {}", node.name, e);
                problems += 1;
            }
        }
    }
    for name in gugu_core::config::duplicate_node_names(&config.nodes) {
        println!("  ✗ 节点名称重复: {name}");
        problems += 1;
    }

    // 未知键不影响启动（守护进程只会告警），但常是拼写或层级写错，值得在体检里点出来。
    for key in &config.unknown_keys {
        println!("  ! 未知配置键 {key}：该项已被忽略");
    }

    match config.daemon.web.validate() {
        Ok(()) if config.daemon.web.fs_roots.is_empty() => {
            println!("  文件浏览: 未设白名单");
        }
        Ok(()) => {
            let roots: Vec<String> = config
                .daemon
                .web
                .fs_roots
                .iter()
                .map(|root| {
                    let root = gugu_core::config::resolve_relative_path(root, &config_dir);
                    if root.is_dir() {
                        format!("✓ {}", root.display())
                    } else {
                        format!("! {}（目录不存在）", root.display())
                    }
                })
                .collect();
            println!("  文件浏览白名单: {}", roots.join(", "));
        }
        Err(e) => {
            println!("  ✗ 文件浏览白名单: {e}");
            problems += 1;
        }
    }

    // 设置页能否保存配置：默认对外监听又没配 Key 时面板只读，体检里先说清楚，
    // 免得打开面板发现「保存并应用」按不动。
    let api_key = config
        .daemon
        .api_key
        .clone()
        .or_else(|| std::env::var("GUGU_API_KEY").ok())
        .filter(|key| !key.trim().is_empty());
    match config.daemon.web.config_blocked(api_key.as_deref()) {
        None => println!("  设置页保存: 开启"),
        Some(reason) => println!("  设置页保存: 只读（{reason}）"),
    }

    let webstack = &config.daemon.webstack;
    if webstack.instances.is_empty() {
        println!(
            "  Web 服务器: 未登记实例（只读能力按常见安装位置自动发现）；写权限{}",
            if webstack.write { "开启" } else { "关闭" }
        );
    } else {
        let stack = gugu_core::webstack::WebStack::new(webstack);
        println!(
            "  Web 服务器: {} 个实例；写权限{}",
            stack.entries().len(),
            if webstack.write {
                "开启（可重载与改配置）"
            } else {
                "关闭（只读，可校验）"
            }
        );
        for instance in stack.entries() {
            match stack.sites(&instance.name) {
                Ok(parsed) => println!(
                    "  ✓ {}  {} {}{}，{} 个站点",
                    instance.name,
                    instance.engine.as_str(),
                    instance.binary.display(),
                    if instance.problem.is_some() {
                        "（有配置项问题）"
                    } else {
                        ""
                    },
                    parsed.sites.len()
                ),
                Err(e) => {
                    println!("  ✗ {}  {}", instance.name, e);
                    problems += 1;
                }
            }
        }
        for problem in stack.problems() {
            println!("  ! {problem}");
        }
    }

    match config.daemon.update.validate() {
        Ok(()) => {
            let update = &config.daemon.update;
            let source = match update.provider {
                gugu_core::config::UpdateProvider::Manifest => format!(
                    "自建清单 {}",
                    update.manifest_url.as_deref().unwrap_or("(未配置)")
                ),
                gugu_core::config::UpdateProvider::Github => {
                    format!("GitHub {}", update.repo.trim())
                }
                gugu_core::config::UpdateProvider::Gitee => {
                    format!("Gitee {}", update.repo.trim())
                }
            };
            let auto = match update.auto {
                gugu_core::config::AutoUpdate::Off => "关闭".to_string(),
                auto => format!("{}（每 {} 小时）", auto.as_str(), update.check_hours),
            };
            println!(
                "  更新: 来源 {source}，自动更新 {auto}{}",
                if update.enabled { "" } else { "，已禁用" }
            );
        }
        Err(e) => {
            println!("  ✗ 更新配置: {e}");
            problems += 1;
        }
    }

    match config.daemon.certs.validate() {
        Ok(()) => {
            let certs = &config.daemon.certs;
            println!(
                "  证书: 临期阈值 {} 天；显式登记 {} 张{}",
                certs.warn_days,
                certs.entries.len(),
                if certs.entries.is_empty() {
                    "（Web 服务配置里引用的证书自动纳入巡检）"
                } else {
                    ""
                }
            );
            for entry in &certs.entries {
                let cert = gugu_core::config::resolve_relative_path(&entry.cert, &config_dir);
                let key = entry
                    .key
                    .as_ref()
                    .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
                let missing: Vec<String> =
                    std::iter::once((cert.is_file(), cert.display().to_string()))
                        .chain(
                            key.iter()
                                .map(|path| (path.is_file(), path.display().to_string())),
                        )
                        .filter(|(exists, _)| !exists)
                        .map(|(_, shown)| shown)
                        .collect();
                if missing.is_empty() {
                    println!("  ✓ 证书 {}  {}", entry.name, cert.display());
                } else {
                    println!("  ! 证书 {}  找不到 {}", entry.name, missing.join("、"));
                }
            }
        }
        Err(e) => {
            println!("  ✗ 证书配置: {e}");
            problems += 1;
        }
    }

    let agent_problems = config.daemon.agent.problems();
    if !agent_problems.is_empty() {
        for problem in &agent_problems {
            println!("  ✗ agent: {problem}");
            problems += 1;
        }
    } else if !config.daemon.agent.enabled {
        println!("  agent: 未启用");
    } else {
        let agent = &config.daemon.agent;
        let policies: Vec<&str> = agent.allow.iter().map(|policy| policy.as_str()).collect();
        println!(
            "  agent: {} 个定义；档位 {}；命令执行{}",
            agent.agents.len(),
            policies.join(" / "),
            if agent.terminal { "允许" } else { "关闭" }
        );
        for entry in &agent.agents {
            let cwd = entry
                .cwd
                .as_ref()
                .map(|path| gugu_core::config::resolve_relative_path(path, &config_dir));
            println!(
                "  ✓ {}  {}{}{}",
                entry.display_name(),
                entry.command,
                if entry.args.is_empty() {
                    String::new()
                } else {
                    format!(" {}", entry.args.join(" "))
                },
                match cwd {
                    Some(path) if path.is_dir() => format!("  [cwd: {}]", path.display()),
                    Some(path) => format!("  [!] 工作目录不存在 {}", path.display()),
                    None => String::new(),
                }
            );
        }
    }

    if problems == 0 {
        if config.unknown_keys.is_empty() {
            println!("结果: 配置有效");
        } else {
            println!(
                "结果: 配置有效（{} 个未知键被忽略）",
                config.unknown_keys.len()
            );
        }
        Ok(())
    } else {
        anyhow::bail!("配置校验失败: {problems} 处问题")
    }
}
