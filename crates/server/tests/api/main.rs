// 接口集成测试：装配在 support.rs，按资源域分文件。
#[path = "../common/mod.rs"]
mod common;

mod support;

mod admin;
mod files;
mod groups;
mod logs;
mod monitor;
mod processes;
