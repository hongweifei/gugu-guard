// 设置页保存配置的门槛：写开关、监听地址与 API Key 的组合。

use super::*;

fn web(addr: &str, config_write: bool) -> WebConfig {
    WebConfig {
        addr: Some(addr.to_string()),
        config_write,
        ..WebConfig::default()
    }
}

#[test]
fn loopback_bind_needs_no_key() {
    for addr in ["127.0.0.1", "127.0.0.5", "::1", "localhost"] {
        assert_eq!(web(addr, true).config_blocked(None), None, "{addr}");
    }
}

#[test]
fn public_bind_is_read_only_without_a_key() {
    for addr in ["0.0.0.0", "::", "192.168.1.10"] {
        let reason = web(addr, true)
            .config_blocked(None)
            .unwrap_or_else(|| panic!("{addr} 应只读"));
        assert!(reason.contains("api_key"), "{reason}");
        assert!(reason.contains(addr), "原因应点名监听地址: {reason}");
    }
}

#[test]
fn a_configured_key_reopens_a_public_bind() {
    assert_eq!(
        web("0.0.0.0", true).config_blocked(Some("hub-secret")),
        None
    );
    // 空白 Key 等于没配，否则「看起来有认证」实际可被空 Key 绕过。
    assert!(web("0.0.0.0", true).config_blocked(Some("   ")).is_some());
}

#[test]
fn the_switch_off_reads_read_only_even_on_loopback() {
    let reason = web("127.0.0.1", false)
        .config_blocked(Some("hub-secret"))
        .expect("开关关闭应只读");
    assert!(reason.contains("config_write"), "{reason}");
}

#[test]
fn the_default_config_is_writable_on_loopback() {
    // 缺省 addr 是 0.0.0.0，回环监听由用户显式指定；这里确认缺省开关是打开的。
    let mut plain = WebConfig::default();
    assert!(plain.config_write, "设置页保存默认开启");
    plain.addr = Some("127.0.0.1".to_string());
    assert_eq!(plain.config_blocked(None), None);
}
