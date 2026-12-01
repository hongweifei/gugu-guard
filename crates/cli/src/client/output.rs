//! CLI 输出：表格、日志行与各类格式化。
//!
//! 只处理“已经拿到手的值”，不发起请求；响应体形状也在这里声明，
//! 字段名拼错会在反序列化时报错，而不是静默变成 0。

use comfy_table::{
    modifiers::UTF8_ROUND_CORNERS, presets::UTF8_FULL, Attribute, Cell, Color, Table,
};
use gugu_core::audit::AuditEntry;
use gugu_core::history::{ExitEvent, ExitStats, MetricPoint, TrafficPoint};
use gugu_core::logs::{LogLevel, LogSearchReport, ParsedLine};
use gugu_core::process::{LogEntry, LogStream};
use gugu_server::agent::{AgentView, Event, EventRecord, PromptResult, SessionDetail, SessionMeta};

use super::types::{NodesResponse, UpdateSnapshot};

pub(crate) fn print_status_table(processes: &[gugu_core::process::ProcessInfo]) {
    if processes.is_empty() {
        println!("暂无进程，使用 gugu add 添加进程");
        return;
    }

    let show_ports = processes.iter().any(|p| !p.listen_ports.is_empty());

    let mut header = vec!["名称", "状态", "PID", "运行时间", "重启次数"];
    if show_ports {
        header.push("端口");
    }
    header.push("连接");
    let mut table = new_table(header);

    for p in processes {
        let status_cell = match &p.status {
            gugu_core::process::ProcessStatus::Running => Cell::new("运行中").fg(Color::Green),
            gugu_core::process::ProcessStatus::Stopped => Cell::new("已停止").fg(Color::Yellow),
            gugu_core::process::ProcessStatus::Starting => Cell::new("启动中").fg(Color::Cyan),
            gugu_core::process::ProcessStatus::Failed(e) => {
                Cell::new(format!("失败: {e}")).fg(Color::Red)
            }
            gugu_core::process::ProcessStatus::Restarting => Cell::new("重启中").fg(Color::Magenta),
            _ => Cell::new("未知").fg(Color::White),
        };

        let uptime = p
            .uptime_secs
            .map(|s| format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60))
            .unwrap_or_default();

        let mut row = vec![
            Cell::new(&p.name),
            status_cell,
            Cell::new(p.pid.map(|id| id.to_string()).unwrap_or_default()),
            Cell::new(uptime),
            Cell::new(p.restart_count),
        ];
        if show_ports {
            row.push(Cell::new(join_ports(&p.listen_ports)));
        }
        row.push(Cell::new(
            if p.connections > 0 || !p.listen_ports.is_empty() {
                p.connections.to_string()
            } else {
                String::new()
            },
        ));
        table.add_row(row);
    }

    println!("{table}");
}

fn join_ports(ports: &[u16]) -> String {
    ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn print_list_table(processes: &[gugu_core::process::ProcessInfo]) {
    if processes.is_empty() {
        println!("暂无进程，使用 gugu add 添加进程");
        return;
    }

    let mut table = new_table(vec!["名称", "命令", "自动启动", "自动重启"]);
    for p in processes {
        let cmd = if p.args.is_empty() {
            p.command.clone()
        } else {
            format!("{} {}", p.command, p.args.join(" "))
        };
        table.add_row(vec![
            Cell::new(&p.name),
            Cell::new(cmd),
            Cell::new(if p.auto_start { "是" } else { "否" }),
            Cell::new(if p.auto_restart { "是" } else { "否" }),
        ]);
    }

    println!("{table}");
}

/// `gugu nodes`：本机与从节点的在线状态、延迟与负载概览。
pub(crate) fn print_nodes_table(body: &NodesResponse) {
    if body.nodes.is_empty() {
        println!("节点表为空");
        return;
    }
    let mut table = new_table(vec![
        "节点",
        "显示名",
        "地址",
        "状态",
        "延迟",
        "版本",
        "进程",
        "备注",
    ]);
    for node in &body.nodes {
        let state = if node.online {
            Cell::new("在线").fg(Color::Green)
        } else {
            Cell::new("离线").fg(Color::Red)
        };
        let latency = node
            .latency_ms
            .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"));
        table.add_row(vec![
            Cell::new(&node.id),
            Cell::new(&node.name),
            Cell::new(node.url.as_deref().unwrap_or("本机")),
            state,
            Cell::new(latency),
            Cell::new(node.version.as_deref().unwrap_or("-")),
            Cell::new(format!("{}/{}", node.running, node.processes)),
            Cell::new(node.last_error.as_deref().unwrap_or("")),
        ]);
    }

    println!("{table}");
    println!(
        "共 {} 个节点；用 --node <节点> 操作从节点",
        body.nodes.len()
    );
}

pub(crate) fn print_log_entries(entries: &[LogEntry]) {
    for entry in entries {
        print_log_line(
            Some(entry.timestamp.with_timezone(&chrono::Local)),
            &entry.stream,
            entry.parsed.as_ref().and_then(|p| p.level),
            log_text(&entry.line, entry.parsed.as_ref()),
        );
    }
    if entries.is_empty() {
        println!("暂无日志");
    }
}

pub(crate) fn print_log_report(report: &LogSearchReport) {
    for hit in &report.hits {
        let at = hit.at().map(|at| at.with_timezone(&chrono::Local));
        print_log_line(
            at,
            &hit.stream,
            hit.parsed.as_ref().and_then(|p| p.level),
            log_text(&hit.line, hit.parsed.as_ref()),
        );
    }
    if report.hits.is_empty() {
        println!("没有命中的日志");
    }
    let files = if report.files.is_empty() {
        String::new()
    } else {
        format!("；文件 {}", report.files.join(", "))
    };
    println!(
        "扫描 {} 行 / {}，命中 {} 条{}{files}",
        report.scanned_lines,
        format_size(report.scanned_bytes as f64),
        report.matched,
        if report.truncated {
            "，结果已截断（只保留最近的命中）"
        } else {
            ""
        }
    );
}

/// 有结构化正文时用正文，否则原样打印整行。
fn log_text<'a>(line: &'a str, parsed: Option<&'a ParsedLine>) -> &'a str {
    parsed
        .and_then(|parsed| parsed.message.as_deref())
        .unwrap_or(line)
}

fn print_log_line(
    at: Option<chrono::DateTime<chrono::Local>>,
    stream: &LogStream,
    level: Option<LogLevel>,
    text: &str,
) {
    let time = at.map_or_else(
        || "--:--:--".to_string(),
        |at| at.format("%H:%M:%S").to_string(),
    );
    let stream_tag = match stream {
        LogStream::Stdout => "OUT",
        LogStream::Stderr => "ERR",
        _ => "???",
    };
    let level_tag = level.map_or_else(
        || "     ".to_string(),
        |level| format!("{:<5}", level.as_str().to_uppercase()),
    );
    println!("[{time}] [{stream_tag}] {level_tag} {text}");
}

fn new_table(header: Vec<&str>) -> Table {
    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL)
        .apply_modifier(UTF8_ROUND_CORNERS);
    table.set_header(
        header
            .into_iter()
            .map(|h| Cell::new(h).add_attribute(Attribute::Bold)),
    );
    table
}

/// 目录列表：类型、名称、大小与修改时间；标题行给出路径与写权限。
pub(crate) fn print_fs_listing(listing: &gugu_core::fs::Listing) {
    let mode = if listing.writable { "可写" } else { "只读" };
    println!(
        "{}（{} 个条目，{mode}）",
        listing.path,
        listing.entries.len()
    );
    if listing.entries.is_empty() {
        println!("（空目录）");
        return;
    }

    let mut table = new_table(vec!["类型", "名称", "大小", "修改时间"]);
    for entry in &listing.entries {
        let kind = match entry.kind {
            gugu_core::fs::EntryKind::Dir => "目录",
            gugu_core::fs::EntryKind::Link => "链接",
            gugu_core::fs::EntryKind::File => "文件",
        };
        let size = if entry.is_dir {
            String::new()
        } else {
            gugu_core::units::format_bytes(entry.size)
        };
        let modified = entry
            .modified
            .map(|at| {
                at.with_timezone(&chrono::Local)
                    .format("%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        table.add_row(vec![
            Cell::new(kind),
            Cell::new(&entry.name),
            Cell::new(size),
            Cell::new(modified),
        ]);
    }
    println!("{table}");
}

/// 终端表格的字节格式：口径与 `gugu_core::units::format_bytes` 一致（1024 进制、一位小数）。
/// 负值在这里没有实际来源，按 0 处理以免出现怪异的负数单位。
fn format_size(bytes: f64) -> String {
    gugu_core::units::format_bytes(bytes.max(0.0) as u64)
}

fn format_rate(bytes_per_sec: f64) -> String {
    format!("{}/s", format_size(bytes_per_sec))
}

pub(crate) fn print_history_table(name: &str, points: &[MetricPoint]) {
    if points.is_empty() {
        println!("进程 {name} 暂无指标记录（守护进程启动后每分钟采样一次）");
        return;
    }
    let mut table = new_table(vec![
        "时间",
        "CPU 平均",
        "CPU 峰值",
        "内存 平均",
        "内存 峰值",
        "连接数",
    ]);
    for p in points {
        table.add_row(vec![
            Cell::new(p.at.format("%m-%d %H:%M")),
            Cell::new(format!("{:.1}%", p.cpu_avg)),
            Cell::new(format!("{:.1}%", p.cpu_peak)),
            Cell::new(format_size(p.mem_avg as f64)),
            Cell::new(format_size(p.mem_peak as f64)),
            Cell::new(p.connections),
        ]);
    }
    println!("{table}");
    println!("共 {} 个采样分钟，最近 24 小时", points.len());
}

pub(crate) fn print_exits(name: &str, events: &[ExitEvent], stats: &ExitStats) {
    let availability = stats
        .availability
        .map(|a| format!("{:.2}%", f64::from(a) * 100.0))
        .unwrap_or_else(|| "无记录".to_string());
    println!("进程 {name} 最近 {} 分钟：", stats.window_minutes);
    println!(
        "退出 {} 次（崩溃 {} 次，主动停止 {} 次，自动拉起 {} 次），累计运行 {}，可用率 {availability}",
        stats.exits,
        stats.crashes,
        stats.manual_stops,
        stats.auto_restarted,
        format_uptime(stats.uptime_secs as i64),
    );
    if events.is_empty() {
        println!("该窗口内没有退出记录");
        return;
    }
    let mut table = new_table(vec!["时间", "退出码", "存活时长", "原因", "自动拉起"]);
    for e in events {
        table.add_row(vec![
            Cell::new(e.at.format("%m-%d %H:%M:%S")),
            Cell::new(
                e.code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "未知".to_string()),
            ),
            Cell::new(format_uptime(e.uptime_secs.unwrap_or(0))),
            Cell::new(if e.stopped {
                "主动停止"
            } else {
                "自行退出"
            }),
            Cell::new(if e.auto_restarted { "是" } else { "否" }),
        ]);
    }
    println!("{table}");
}

pub(crate) fn print_net_table(points: &[TrafficPoint], latest: Option<&TrafficPoint>) {
    if points.is_empty() {
        let current = latest.map_or_else(
            || "当前无读数".to_string(),
            |l| {
                format!(
                    "当前 ↓{} ↑{}",
                    format_rate(l.rx_bytes_per_sec),
                    format_rate(l.tx_bytes_per_sec)
                )
            },
        );
        println!("暂无带宽记录（守护进程启动后每分钟采样一次，{current}）");
        return;
    }
    let mut table = new_table(vec!["时间", "下行", "上行"]);
    for p in points {
        table.add_row(vec![
            Cell::new(p.at.format("%m-%d %H:%M")),
            Cell::new(format_rate(p.rx_bytes_per_sec)),
            Cell::new(format_rate(p.tx_bytes_per_sec)),
        ]);
    }
    println!("{table}");
    println!("整机所有物理网卡合计（不含回环），非单进程口径");
}

pub(crate) fn print_update(snapshot: &UpdateSnapshot) {
    println!("当前版本: {}（{}）", snapshot.current, snapshot.platform);
    match &snapshot.latest {
        Some(release) => {
            println!("最新版本: {}", release.version);
            if let Some(published) = &release.published_at {
                println!("发布时间: {published}");
            }
            if let Some(page) = &release.page_url {
                println!("发布页:   {page}");
            }
            if let Some(notes) = &release.notes {
                let notes = notes.trim();
                if !notes.is_empty() {
                    println!("更新说明:");
                    for line in notes.lines().take(20) {
                        println!("  {line}");
                    }
                }
            }
        }
        None => println!("最新版本: 尚未检查"),
    }
    println!(
        "自动更新: {}（每 {} 小时检查，来源 {}/{}）",
        auto_label(&snapshot.config.auto),
        snapshot.config.check_hours,
        snapshot.config.provider,
        snapshot.config.repo
    );
    if let Some(error) = &snapshot.error {
        println!("检查错误: {error}");
    }
    if !snapshot.available {
        println!("状态:     已是最新版本");
    } else if snapshot.can_apply {
        println!("状态:     有新版本可用，运行 gugu update 安装");
    } else {
        println!("状态:     有新版本，但当前环境不具备一键更新条件（缺少本平台安装包或停止通道）");
    }
    if let Some(checked) = &snapshot.checked_at {
        println!("上次检查: {checked}");
    }
    if let Some(message) = &snapshot.message {
        println!("阶段:     {}（{message}）", snapshot.phase);
    }
}

fn auto_label(auto: &str) -> &str {
    match auto {
        "check" => "仅自动检查",
        "install" => "自动安装",
        _ => "关闭",
    }
}

fn format_uptime(secs: i64) -> String {
    let secs = secs.max(0);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

pub(crate) fn print_audit(entries: &[AuditEntry], retention_days: i64) {
    if entries.is_empty() {
        println!("暂无操作记录（只记录会改变状态的写操作）");
        return;
    }
    let show_detail = entries.iter().any(|entry| entry.detail.is_some());
    let mut header = vec!["时间", "操作", "对象", "结果", "来源", "客户端", "耗时"];
    if show_detail {
        header.push("备注");
    }
    let mut table = new_table(header);
    for entry in entries {
        let at = entry.at.with_timezone(&chrono::Local);
        let mut row = vec![
            Cell::new(at.format("%m-%d %H:%M:%S")),
            Cell::new(format!("{} ({})", entry.label, entry.action)),
            Cell::new(entry.target.as_deref().unwrap_or("-")),
            if entry.ok {
                Cell::new("成功").fg(Color::Green)
            } else {
                Cell::new(format!("失败 {}", entry.status)).fg(Color::Red)
            },
            Cell::new(&entry.client),
            Cell::new(actor_of(entry)),
            Cell::new(format_duration(entry.duration_ms)),
        ];
        if show_detail {
            row.push(Cell::new(entry.detail.as_deref().unwrap_or("")));
        }
        table.add_row(row);
    }
    println!("{table}");
    println!(
        "共 {} 条（新的在前），保留最近 {retention_days} 天",
        entries.len()
    );
}

/// 客户端类型：CLI 自带 UA，浏览器带 Mozilla，其余原样展示。
fn actor_of(entry: &AuditEntry) -> String {
    let Some(user_agent) = entry.user_agent.as_deref() else {
        return "-".to_string();
    };
    if user_agent.starts_with("gugu-cli/") {
        return format!("CLI ({})", user_agent.trim_start_matches("gugu-cli/"));
    }
    if user_agent.contains("PowerShell") {
        return "PowerShell".to_string();
    }
    if user_agent.contains("Mozilla") {
        return "WebUI".to_string();
    }
    user_agent.chars().take(24).collect()
}

fn format_duration(millis: u64) -> String {
    if millis == 0 {
        "<1 ms".to_string()
    } else if millis < 1000 {
        format!("{millis} ms")
    } else {
        format!("{:.1} s", millis as f64 / 1000.0)
    }
}

// ── Web 服务器 ─────────────────────────────────────────

/// 实例列表：一眼看清哪个在跑、监听什么、配置在哪。
pub(crate) fn print_web_instances(instances: &[gugu_core::webstack::InstanceView], write: bool) {
    let mode = if write { "可写" } else { "只读" };
    println!("纳管 {} 个实例（{mode}）", instances.len());
    if instances.is_empty() {
        println!(
            "没有发现实例：在 gugu.toml 的 [[daemon.webstack.instances]] 里登记 binary 与 config"
        );
        return;
    }
    let mut table = new_table(vec!["实例", "引擎", "版本", "状态", "站点", "监听", "配置"]);
    for item in instances {
        let status = if item.problem.is_some() {
            "不可用".to_string()
        } else if item.running {
            match item.pid {
                Some(pid) => format!("运行中 · pid {pid}"),
                None => "运行中".to_string(),
            }
        } else {
            "已停止".to_string()
        };
        let listening = join_ports(&item.listening);
        table.add_row(vec![
            Cell::new(&item.name),
            Cell::new(&item.engine),
            Cell::new(item.version.as_deref().unwrap_or("-")),
            Cell::new(status),
            Cell::new(item.site_count),
            Cell::new(listening),
            Cell::new(&item.config),
        ]);
    }
    println!("{table}");
    for item in instances {
        if let Some(problem) = &item.problem {
            println!("{}：{problem}", item.name);
        } else if let Some(error) = &item.config_error {
            println!("{}：读取配置失败：{error}", item.name);
        } else if let Some(hint) = &item.config_warning {
            println!("{}：配置提示：{hint}", item.name);
        }
    }
}

/// 实例详情：先给配置、二进制与状态，再列站点。
pub(crate) fn print_web_detail(detail: &gugu_core::webstack::InstanceDetail) {
    let view = &detail.view;
    println!(
        "{}（{} {}）",
        view.name,
        view.engine,
        view.version.as_deref().unwrap_or("版本未知")
    );
    println!("  配置: {}", view.config);
    println!("  二进制: {}", view.binary);
    let status = if view.problem.is_some() {
        "不可用".to_string()
    } else if view.running {
        match view.pid {
            Some(pid) => format!("运行中 · pid {pid}"),
            None => "运行中".to_string(),
        }
    } else {
        "已停止".to_string()
    };
    println!("  状态: {status}");
    if !view.listening.is_empty() {
        println!("  监听: {}", join_ports(&view.listening));
    }
    if let Some(problem) = &view.problem {
        println!("  问题: {problem}");
    }
    println!();
    print_web_sites(&detail.sites);
    for warning in &detail.warnings {
        eprintln!("解析告警: {warning}");
    }
}

/// 站点表格：域名、监听、静态根、上游与来源文件行。
pub(crate) fn print_web_sites(sites: &[gugu_core::webstack::Site]) {
    if sites.is_empty() {
        println!("（没有解析到站点）");
        return;
    }
    let mut table = new_table(vec!["域名", "监听", "根目录", "上游", "TLS", "来源"]);
    for site in sites {
        let names = if site.names.is_empty() {
            "-".to_string()
        } else {
            site.names.join(" ")
        };
        let listen = site.listen.join(" ");
        table.add_row(vec![
            Cell::new(names),
            Cell::new(listen),
            Cell::new(site.root.as_deref().unwrap_or("")),
            Cell::new(site.upstream.as_deref().unwrap_or("")),
            Cell::new(if site.ssl { "是" } else { "" }),
            Cell::new(format!("{}:{}", site.file, site.line)),
        ]);
    }
    println!("{table}");
}

/// 校验与重载共用一段输出：命令、耗时与工具原话。
pub(crate) fn print_web_check(report: &gugu_core::webstack::CheckReport) {
    println!(
        "{}：{}（{} ms）",
        if report.ok { "通过" } else { "未通过" },
        report.command,
        report.elapsed_ms
    );
    if !report.output.is_empty() {
        println!("{}", report.output);
    }
}

// ── 证书 ─────────────────────────────────────────────

/// 巡检汇总：每张证书一行，问题逐条列在表下。
pub(crate) fn print_cert_inspections(
    inspections: &[gugu_core::cert::Inspection],
    warn_days: i64,
    acme_enabled: bool,
) {
    let failing = inspections.iter().filter(|item| !item.ok).count();
    let expiring = inspections
        .iter()
        .filter(|item| {
            item.findings
                .iter()
                .any(|finding| finding.code == "cert.expiring")
        })
        .count();
    println!(
        "纳管 {} 张证书（通过 {}、不通过 {failing}、临期 {expiring}；临期阈值 {warn_days} 天）",
        inspections.len(),
        inspections.len() - failing
    );
    println!(
        "自动续期{}",
        if acme_enabled {
            "已启用"
        } else {
            "未启用（daemon.certs.acme.enabled 为 false）"
        }
    );

    if inspections.is_empty() {
        println!("没有待检证书：在 daemon.webstack.instances 里纳管 nginx / Caddy，或写 [daemon.certs.entries]");
        return;
    }

    let mut table = new_table(vec!["名称", "来源", "到期", "剩余", "结论"]);
    for item in inspections {
        table.add_row(vec![
            Cell::new(&item.name),
            Cell::new(&item.origin),
            Cell::new(cert_expiry(item)),
            Cell::new(cert_remaining(item)),
            cert_verdict(item),
        ]);
    }
    println!("{table}");

    let problems: Vec<_> = inspections
        .iter()
        .filter(|item| !item.findings.is_empty())
        .collect();
    if !problems.is_empty() {
        println!("问题：");
        for item in problems {
            for finding in &item.findings {
                println!(
                    "  [{}] {}：{}",
                    cert_level(finding.level),
                    item.name,
                    finding.message
                );
            }
        }
    }
}

/// 续期计划：没有订单时返回 false，由调用方决定是否提示配置入口。
pub(crate) fn print_cert_plan(plan: &[gugu_core::cert::PlanItem]) -> bool {
    if plan.is_empty() {
        return false;
    }
    let due = plan.iter().filter(|item| item.due).count();
    println!("续期计划（{due} 个到期）");
    let mut table = new_table(vec!["订单", "域名", "剩余", "状态"]);
    for item in plan {
        table.add_row(vec![
            Cell::new(&item.name),
            Cell::new(item.domains.join(" ")),
            Cell::new(match item.days_left {
                Some(days) if days < 0 => format!("已过期 {} 天", -days),
                Some(days) => format!("{days} 天"),
                None => "-".to_string(),
            }),
            Cell::new(if item.due { "到期" } else { "未到期" }).fg(if item.due {
                Color::Yellow
            } else {
                Color::Green
            }),
        ]);
    }
    println!("{table}");
    for item in plan.iter().filter(|item| item.due) {
        println!("  {}：{}", item.name, item.reason);
    }
    true
}

/// 续期结果：逐条成功或失败，随后是重载情况与补充说明。
pub(crate) fn print_cert_renew(
    outcomes: &[gugu_core::cert::Outcome],
    reloads: &[(String, bool, String)],
    note: &str,
) {
    if outcomes.is_empty() {
        println!("没有需要续期的订单");
    }
    for outcome in outcomes {
        if outcome.ok {
            let days = outcome
                .days_left
                .map(|days| format!("，剩余 {days} 天"))
                .unwrap_or_default();
            println!("{}：{}{days}", outcome.name, outcome.message);
        } else {
            eprintln!("{}：{}", outcome.name, outcome.message);
        }
    }
    for (instance, ok, message) in reloads {
        if *ok {
            println!("重载 {instance}：通过");
        } else {
            eprintln!("重载 {instance}：失败——{message}");
        }
    }
    if !note.is_empty() {
        println!("{note}");
    }
}

fn cert_expiry(item: &gugu_core::cert::Inspection) -> String {
    item.chains
        .first()
        .and_then(|chain| chain.leaf())
        .map(|leaf| leaf.not_after.chars().take(10).collect())
        .unwrap_or_else(|| "-".to_string())
}

fn cert_remaining(item: &gugu_core::cert::Inspection) -> String {
    match item.seconds_left() {
        Some(seconds) if seconds <= 0 => {
            let days = item
                .chains
                .first()
                .and_then(|chain| chain.leaf())
                .map_or(0, |leaf| leaf.days_left);
            format!("已过期 {} 天", -days)
        }
        Some(seconds) => format!("{} 天", seconds / 86_400),
        None => "-".to_string(),
    }
}

fn cert_verdict(item: &gugu_core::cert::Inspection) -> Cell {
    if item.has(gugu_core::cert::Level::Error) {
        Cell::new("不通过").fg(Color::Red)
    } else if item.has(gugu_core::cert::Level::Warn) {
        Cell::new("警告").fg(Color::Yellow)
    } else {
        Cell::new("通过").fg(Color::Green)
    }
}

fn cert_level(level: gugu_core::cert::Level) -> &'static str {
    match level {
        gugu_core::cert::Level::Error => "错误",
        gugu_core::cert::Level::Warn => "警告",
        gugu_core::cert::Level::Info => "提示",
    }
}

// ── 数据库 ─────────────────────────────────────────────

/// 实例列表：一眼看清哪个在跑、监听什么、配置文件在哪。
pub(crate) fn print_db_instances(instances: &[gugu_core::dbstack::InstanceView], write: bool) {
    let mode = if write { "可写" } else { "只读" };
    println!("纳管 {} 个数据库实例（{mode}）", instances.len());
    if instances.is_empty() {
        println!(
            "没有发现实例：在 gugu.toml 的 [[daemon.dbstack.instances]] 里登记 kind 与 config"
        );
        return;
    }
    let mut table = new_table(vec!["实例", "引擎", "版本", "状态", "端口", "连接", "配置"]);
    for item in instances {
        table.add_row(vec![
            Cell::new(&item.name),
            Cell::new(&item.engine),
            Cell::new(item.version.as_deref().unwrap_or("-")),
            Cell::new(db_status(item)),
            Cell::new(db_endpoint(item)),
            Cell::new(item.connections),
            Cell::new(item.config.as_deref().unwrap_or("-")),
        ]);
    }
    println!("{table}");
    for item in instances {
        if let Some(problem) = &item.problem {
            println!("{}：{problem}", item.name);
        } else if let Some(error) = &item.config_error {
            println!("{}：{error}", item.name);
        }
    }
}

/// 实例详情：先给端点与运行状态，再列关键参数与巡检结论。
pub(crate) fn print_db_detail(detail: &gugu_core::dbstack::InstanceDetail) {
    let view = &detail.view;
    println!(
        "{}（{} {}）",
        view.name,
        view.engine,
        view.version.as_deref().unwrap_or("版本未知")
    );
    println!("  配置: {}", view.config.as_deref().unwrap_or("-"));
    println!("  二进制: {}", view.binary.as_deref().unwrap_or("-"));
    if let Some(datadir) = &view.datadir {
        println!("  数据目录: {datadir}");
    }
    println!("  端点: {}", db_endpoint(view));
    if let Some(process) = &view.process {
        println!("  受管进程: {process}");
    }
    println!("  状态: {}", db_status(view));
    if let Some(problem) = &view.problem {
        println!("  问题: {problem}");
    }
    if let Some(error) = &view.config_error {
        println!("  配置错误: {error}");
    }

    if detail.settings.is_empty() {
        println!();
        println!("（没有读到可展示的参数）");
    } else {
        println!();
        let mut table = new_table(vec!["参数", "值", "位置"]);
        for setting in &detail.settings {
            let place = match (&setting.section, setting.line) {
                (Some(section), line) if line > 0 => format!("[{section}] 第 {line} 行"),
                (None, line) if line > 0 => format!("第 {line} 行"),
                (Some(section), _) => format!("[{section}]"),
                (None, _) => "文件头".to_string(),
            };
            table.add_row(vec![
                Cell::new(&setting.key),
                Cell::new(&setting.value),
                Cell::new(place),
            ]);
        }
        println!("{table}");
    }

    println!();
    print_db_findings(&detail.findings);
}

/// 巡检结论：通过与否、耗时与逐条问题。
pub(crate) fn print_db_check(report: &gugu_core::dbstack::CheckReport) {
    println!(
        "{}：{}（{} ms）",
        if report.ok { "通过" } else { "未通过" },
        report.engine,
        report.elapsed_ms
    );
    print_db_findings(&report.findings);
}

pub(crate) fn print_db_findings(findings: &[gugu_core::dbstack::Finding]) {
    if findings.is_empty() {
        println!("（没有发现问题）");
        return;
    }
    for finding in findings {
        let level = match finding.level {
            gugu_core::dbstack::Level::Info => "提示",
            gugu_core::dbstack::Level::Warn => "警告",
            gugu_core::dbstack::Level::Error => "错误",
        };
        match finding.line {
            Some(line) => println!(
                "[{level}] 第 {line} 行 {}：{}",
                finding.code, finding.message
            ),
            None => println!("[{level}] {}：{}", finding.code, finding.message),
        }
    }
}

/// SQLite 没有服务端进程，状态按库文件是否可读表达。
fn db_status(view: &gugu_core::dbstack::InstanceView) -> String {
    if view.problem.is_some() {
        return "不可用".to_string();
    }
    if view.engine == "sqlite" {
        return match &view.config_error {
            Some(_) => "文件不可读".to_string(),
            None => "库文件".to_string(),
        };
    }
    if view.running {
        return match view.pid {
            Some(pid) => format!("运行中 · pid {pid}"),
            None => "运行中".to_string(),
        };
    }
    "已停止".to_string()
}

/// 端点：有端口给 `主机:端口`，只有套接字时给套接字路径。
fn db_endpoint(view: &gugu_core::dbstack::InstanceView) -> String {
    match (view.host.as_deref(), view.port) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (None, Some(port)) => port.to_string(),
        _ => view.socket.clone().unwrap_or_else(|| "-".to_string()),
    }
}

/// 查询结果：有列就排成表格，没有列（Redis、写语句）就打印客户端原话。
pub(crate) fn print_db_query(result: &gugu_core::dbstack::QueryResult) {
    let mode = if result.read_only { "只读" } else { "写" };
    if result.columns.is_empty() {
        println!("{} · {mode}（{} ms）", result.engine, result.elapsed_ms);
        let output = result.output.trim();
        println!(
            "{}",
            if output.is_empty() {
                "（没有输出）"
            } else {
                output
            }
        );
        return;
    }
    println!(
        "{} 行{} · {mode}（{} ms）",
        result.rows.len(),
        if result.truncated {
            "（已截断）"
        } else {
            ""
        },
        result.elapsed_ms
    );
    let mut table = new_table(result.columns.iter().map(String::as_str).collect());
    for row in &result.rows {
        table.add_row(row.iter().map(Cell::new).collect::<Vec<_>>());
    }
    println!("{table}");
    if result.truncated {
        println!("结果已按上限截断；用 --limit 调整，最多 1000 行");
    }
}

/// 新备份落地的回执。
pub(crate) fn print_db_backup(outcome: &gugu_core::dbstack::BackupOutcome) {
    let file = &outcome.file;
    println!(
        "已备份 {}（{}，耗时 {} ms）",
        file.name,
        gugu_core::units::format_bytes(file.bytes),
        outcome.elapsed_ms
    );
    println!("位置：{}", file.path);
    if !outcome.pruned.is_empty() {
        println!("按保留份数清理：{}", outcome.pruned.join("、"));
    }
}

/// 备份清单：目录、保留份数与文件表。
pub(crate) fn print_db_backups(listing: &crate::client::db::BackupListing) {
    println!(
        "备份目录：{}（每实例保留 {} 份）",
        listing.dir, listing.keep
    );
    if listing.backups.is_empty() {
        println!("还没有备份");
        return;
    }
    let mut table = new_table(vec!["文件", "大小", "时间"]);
    for file in &listing.backups {
        table.add_row(vec![
            Cell::new(&file.name),
            Cell::new(gugu_core::units::format_bytes(file.bytes)),
            Cell::new(local_stamp(&file.at)),
        ]);
    }
    println!("{table}");
}

/// 接口给出的时间是 RFC 3339（UTC），命令行按本机时区显示到分钟。
fn local_stamp(at: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(at) {
        Ok(time) => time
            .with_timezone(&chrono::Local)
            .format("%m-%d %H:%M")
            .to_string(),
        Err(_) => at.to_string(),
    }
}

// ── agent 会话 ─────────────────────────────────────────

pub(crate) fn print_agent_sessions(sessions: &[SessionMeta]) {
    if sessions.is_empty() {
        println!("还没有会话，用 `gugu agent new --agent <名字>` 建一个");
        return;
    }
    let mut table = new_table(vec![
        "会话", "标题", "状态", "agent", "节点", "档位", "轮数", "更新",
    ]);
    for session in sessions {
        let tone = match session.status {
            gugu_server::agent::SessionStatus::Ready => Color::Green,
            gugu_server::agent::SessionStatus::Busy => Color::Cyan,
            gugu_server::agent::SessionStatus::Connecting => Color::Yellow,
            gugu_server::agent::SessionStatus::Closed => Color::White,
            gugu_server::agent::SessionStatus::Failed => Color::Red,
        };
        let status = Cell::new(status_label(session.status.as_str())).fg(tone);
        let mut title = session.title.clone();
        if !session.note.is_empty() && !session.status.is_live() {
            title.push_str(&format!("（{}）", session.note));
        }
        table.add_row(vec![
            Cell::new(&session.id),
            Cell::new(title),
            status,
            Cell::new(&session.agent_label),
            Cell::new(&session.node_label),
            Cell::new(session.policy.to_string()),
            Cell::new(session.turns),
            Cell::new(local_stamp(&session.updated_at.to_rfc3339())),
        ]);
    }
    println!("{table}");
}

pub(crate) fn print_agent_definitions(
    agents: &[AgentView],
    allow: &[String],
    enabled: bool,
    terminal: bool,
) {
    if !enabled {
        println!("agent 功能未启用：把 daemon.agent.enabled 设为 true");
    }
    if agents.is_empty() {
        println!("没有定义 agent：在 [[daemon.agent.agents]] 里登记命令与参数");
    } else {
        let mut table = new_table(vec![
            "名字",
            "显示名",
            "命令",
            "参数",
            "工作目录",
            "环境变量",
        ]);
        for agent in agents {
            table.add_row(vec![
                Cell::new(&agent.name),
                Cell::new(&agent.label),
                Cell::new(&agent.command),
                Cell::new(agent.args.join(" ")),
                Cell::new(agent.cwd.clone().unwrap_or_default()),
                Cell::new(agent.env_keys.join(",")),
            ]);
        }
        println!("{table}");
    }
    let policies = if allow.is_empty() {
        "无".to_string()
    } else {
        allow.join("、")
    };
    println!("可选权限档位：{policies}");
    println!(
        "命令执行：{}",
        if terminal {
            "允许（工作区与完全允许档内可用）"
        } else {
            "已关闭"
        }
    );
}

pub(crate) fn print_agent_detail(detail: &SessionDetail) {
    let meta = &detail.meta;
    println!("会话      {}", meta.id);
    println!("标题      {}", meta.title);
    println!("agent     {}（{}）", meta.agent_label, meta.agent);
    println!("节点      {}", meta.node_label);
    println!("工作目录  {}", meta.cwd);
    println!("权限档位  {}", meta.policy);
    println!("状态      {}", meta.status.as_str());
    if !meta.note.is_empty() {
        println!("备注      {}", meta.note);
    }
    println!("轮数      {}", meta.turns);
    println!(
        "续接      {}",
        if meta.loadable {
            "支持 session/load"
        } else {
            "外部 agent 未声明 session/load，历史只能查看"
        }
    );
    if meta.resumed {
        println!("本次连接  由 session/load 续接");
    }
    if !detail.events.is_empty() {
        println!("最近事件");
        for record in &detail.events {
            if let Some(line) = describe(&record.event) {
                println!("  {} {}", local_stamp(&record.at.to_rfc3339()), line);
            }
        }
    }
}

/// 一轮提示返回后回放这一轮的输出，并把停止原因与耗时放在末尾。
pub(crate) fn print_agent_reply(events: &[EventRecord], result: &PromptResult) {
    for record in events {
        // 状态变化与用户回声不属于回复正文，详情里已经单独展示。
        if matches!(
            record.event,
            Event::Status { .. } | Event::UserMessage { .. } | Event::Stop { .. }
        ) {
            continue;
        }
        if let Some(line) = describe(&record.event) {
            println!("{line}");
        }
    }
    println!();
    println!("（{}，{} ms）", result.stop_reason, result.elapsed_ms);
}

/// 事件转成一行文字；工具与权限留在流里，方便对照 agent 的动作。
fn describe(event: &Event) -> Option<String> {
    match event {
        Event::Message { text } => Some(text.clone()),
        Event::Thought { text } => Some(format!("（思考）{text}")),
        Event::Tool {
            title,
            kind,
            status,
            ..
        } => Some(format!("[工具 {kind}/{status}] {title}")),
        Event::Permission {
            tool,
            decision,
            reason,
        } => Some(if reason.is_empty() {
            format!("[权限 {decision}] {tool}")
        } else {
            format!("[权限 {decision}] {tool}：{reason}")
        }),
        Event::Plan { entries } => Some(format!("[计划] {}", entries.join("；"))),
        Event::Stop { reason } => Some(format!("[结束] {reason}")),
        Event::Error { message } => Some(format!("[错误] {message}")),
        Event::Status { state, note } => {
            let label = status_label(state);
            Some(if note.is_empty() || note == label {
                format!("[状态] {label}")
            } else {
                format!("[状态] {label}：{note}")
            })
        }
        Event::UserMessage { text } => Some(format!("> {text}")),
    }
}

/// 会话状态的中文说法；事件里带的是英文标识，列表与回放共用一套。
fn status_label(state: &str) -> &str {
    match state {
        "connecting" => "连接中",
        "ready" => "就绪",
        "busy" => "运行中",
        "closed" => "已关闭",
        "failed" => "失败",
        other => other,
    }
}
