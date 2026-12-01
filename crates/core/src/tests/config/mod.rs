// 配置测试的公共底座：把配置类型与一份最小可用配置交给各域文件。
pub(crate) use crate::config::*;
pub(crate) use std::collections::HashMap;
pub(crate) use std::path::PathBuf;

pub(crate) fn minimal_config() -> ProcessConfig {
    ProcessConfig {
        command: "echo".to_string(),
        args: Vec::new(),
        working_dir: None,
        env: HashMap::new(),
        auto_start: true,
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
mod manage;
mod nodes;
mod panel;
mod parse;
mod paths;
mod ports;
mod unknown;
mod validate;
mod write;
