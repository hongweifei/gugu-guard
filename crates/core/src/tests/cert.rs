//! 证书解析与巡检：用自签证书覆盖有效期、域名、私钥配对与链完整性四类结论。

use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use rcgen::{CertificateParams, KeyPair};

use super::support;
use crate::cert::{self, collect, covers, inspect, CertConfig, CertEntry, Level, Origin, Target};
use crate::webstack::{InstanceConfig, WebStack, WebStackConfig};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0)
        .single()
        .expect("固定基准时间")
}

/// 相对基准时间偏移若干天，rcgen 用 `time` 的时间类型。
fn offset(days: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp(now().timestamp() + days * 86_400).expect("时间偏移")
}

fn params(hosts: &[&str], not_before: i64, not_after: i64) -> CertificateParams {
    let mut params =
        CertificateParams::new(hosts.iter().map(ToString::to_string).collect::<Vec<_>>())
            .expect("构造证书参数");
    params.not_before = offset(not_before);
    params.not_after = offset(not_after);
    if let Some(host) = hosts.first() {
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, *host);
    }
    params
}

/// 生成一张自签证书，返回证书 PEM 与私钥 PEM。
fn self_signed(hosts: &[&str], not_before: i64, not_after: i64) -> (String, String) {
    let key = KeyPair::generate().expect("生成密钥");
    let certificate = params(hosts, not_before, not_after)
        .self_signed(&key)
        .expect("签发自签证书");
    (certificate.pem(), key.serialize_pem())
}

/// 生成一张由自建 CA 签发的证书，返回叶证书、叶私钥与 CA 证书 PEM。
fn issued(hosts: &[&str], not_before: i64, not_after: i64) -> (String, String, String) {
    let ca_key = KeyPair::generate().expect("生成 CA 密钥");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("构造 CA 参数");
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Gugu Test CA");
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca_params.not_before = offset(-1);
    ca_params.not_after = offset(3650);
    let ca_cert = ca_params.clone().self_signed(&ca_key).expect("签发 CA");
    let issuer = rcgen::Issuer::new(ca_params, ca_key);

    let leaf_key = KeyPair::generate().expect("生成叶密钥");
    let leaf = params(hosts, not_before, not_after)
        .signed_by(&leaf_key, &issuer)
        .expect("签发叶证书");
    (leaf.pem(), leaf_key.serialize_pem(), ca_cert.pem())
}

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("写入测试文件");
    path
}

fn target(dir: &Path, hosts: &[&str], cert_body: &str, key_body: Option<&str>) -> Target {
    let host = hosts.first().copied().unwrap_or("example.test");
    Target {
        name: host.to_string(),
        cert: write(dir, "cert.pem", cert_body),
        key: key_body.map(|body| write(dir, "key.pem", body)),
        hosts: hosts.iter().map(ToString::to_string).collect(),
        origin: "测试".to_string(),
        source: Origin::Config,
    }
}

#[test]
fn 有效证书巡检通过() {
    let dir = support::tempdir();
    let (cert_body, key_body) = self_signed(&["example.test"], -1, 90);
    let report = inspect(
        &target(dir.path(), &["example.test"], &cert_body, Some(&key_body)),
        now(),
    );

    assert!(report.ok, "{:?}", report.findings);
    assert_eq!(report.key_matched, Some(true));
    let leaf = report.chains[0].leaf().expect("叶证书");
    assert!(leaf.san.contains(&"example.test".to_string()));
    assert_eq!(leaf.key_algorithm, "EC P-256");
    assert!(leaf.self_signed);
}

#[test]
fn 过期证书判错误() {
    let dir = support::tempdir();
    let (cert_body, _) = self_signed(&["example.test"], -60, -1);
    let report = inspect(
        &target(dir.path(), &["example.test"], &cert_body, None),
        now(),
    );

    assert!(!report.ok);
    assert!(report
        .findings
        .iter()
        .any(|item| item.code == "cert.expired"));
}

#[test]
fn 临期证书给警告() {
    let dir = support::tempdir();
    let (cert_body, _) = self_signed(&["example.test"], -1, 10);
    let report = inspect(
        &target(dir.path(), &["example.test"], &cert_body, None),
        now(),
    );

    assert!(report.ok);
    assert!(report
        .findings
        .iter()
        .any(|item| item.level == Level::Warn && item.code == "cert.expiring"));
}

#[test]
fn 域名不覆盖判错误() {
    let dir = support::tempdir();
    let (cert_body, _) = self_signed(&["example.test"], -1, 90);
    let report = inspect(
        &target(dir.path(), &["other.test"], &cert_body, None),
        now(),
    );

    assert!(!report.ok);
    assert!(report
        .findings
        .iter()
        .any(|item| item.code == "cert.host-missing"));
}

#[test]
fn 私钥错配判错误() {
    let dir = support::tempdir();
    let (cert_body, _) = self_signed(&["example.test"], -1, 90);
    let other = KeyPair::generate().expect("生成另一把密钥");
    let report = inspect(
        &target(
            dir.path(),
            &["example.test"],
            &cert_body,
            Some(&other.serialize_pem()),
        ),
        now(),
    );

    assert!(!report.ok);
    assert_eq!(report.key_matched, Some(false));
    assert!(report
        .findings
        .iter()
        .any(|item| item.code == "cert.key-mismatch"));
}

#[test]
fn 只有叶证书给链提示() {
    let dir = support::tempdir();
    let (leaf, key, _) = issued(&["example.test"], -1, 90);
    let report = inspect(
        &target(dir.path(), &["example.test"], &leaf, Some(&key)),
        now(),
    );

    assert!(report.ok, "{:?}", report.findings);
    assert!(report
        .findings
        .iter()
        .any(|item| item.code == "cert.chain-short"));
}

#[test]
fn 叶证书与中间证书一并写入时链完整() {
    let dir = support::tempdir();
    let (leaf, key, ca) = issued(&["example.test"], -1, 90);
    let bundle = format!("{leaf}{ca}");
    let report = inspect(
        &target(dir.path(), &["example.test"], &bundle, Some(&key)),
        now(),
    );

    assert!(report.ok, "{:?}", report.findings);
    assert_eq!(report.chains[0].certificates.len(), 2);
    assert!(!report
        .findings
        .iter()
        .any(|item| item.code == "cert.chain-short"));
    assert_eq!(report.chains[0].certificates[1].key_algorithm, "EC P-256");
}

#[test]
fn 非证书文件报解析错误() {
    let dir = support::tempdir();
    let target = target(dir.path(), &["example.test"], "not a certificate\n", None);
    let report = inspect(&target, now());

    assert!(!report.ok);
    assert!(report.findings.iter().any(|item| item.code == "cert.parse"));
}

#[test]
fn 通配符按单层匹配() {
    let san = vec!["*.example.test".to_string(), "example.test".to_string()];

    assert!(covers(&san, "api.example.test"));
    assert!(covers(&san, "example.test"));
    assert!(covers(&san, "API.Example.Test"));
    assert!(!covers(&san, "deep.api.example.test"));
    assert!(!covers(&san, "other.test"));
}

#[test]
fn 站点侧读取只取叶证书字段() {
    let dir = support::tempdir();
    let (cert_body, _) = self_signed(&["example.test"], -1, 90);
    let path = write(dir.path(), "site.pem", &cert_body);

    let chain = cert::read(&path, now());
    let leaf = chain.leaf().expect("叶证书");

    assert_eq!(leaf.san, vec!["example.test".to_string()]);
    assert!(leaf.seconds_left > 0);
}

/// 造一个只用于解析的 Web 服务器实例：二进制给空文件，够 `is_file` 通过即可。
fn stack(dir: &Path, conf: &str) -> WebStack {
    let binary = write(dir, "nginx", "");
    let config = write(dir, "nginx.conf", conf);
    WebStack::new(&WebStackConfig {
        write: false,
        instances: vec![InstanceConfig {
            name: "edge".to_string(),
            kind: Some("nginx".to_string()),
            binary: Some(binary),
            config: Some(config),
            admin: None,
        }],
    })
}

#[test]
fn 站点里的证书路径被补成绝对路径() {
    let dir = support::tempdir();
    let stack = stack(
        dir.path(),
        "events {}\nhttp {\n  server {\n    listen 443 ssl;\n    server_name a.test;\n    ssl_certificate certs/a.pem;\n    ssl_certificate_key certs/a.key;\n  }\n}\n",
    );

    let sources = collect(&stack, &CertConfig::default());

    assert_eq!(sources.targets.len(), 1);
    let target = &sources.targets[0];
    assert_eq!(target.name, "a.test");
    assert_eq!(target.source, Origin::Scan);
    assert_eq!(target.cert, dir.path().join("certs").join("a.pem"));
    assert_eq!(
        target.key.as_ref(),
        Some(&dir.path().join("certs").join("a.key"))
    );
    assert_eq!(target.hosts, vec!["a.test".to_string()]);
    assert!(target.origin.contains("edge"), "{}", target.origin);
}

#[test]
fn 同一证书被两个站点引用时合成一条() {
    let dir = support::tempdir();
    let stack = stack(
        dir.path(),
        "events {}\nhttp {\n  server {\n    listen 443 ssl;\n    server_name a.test;\n    ssl_certificate shared.pem;\n  }\n  server {\n    listen 443 ssl;\n    server_name b.test;\n    ssl_certificate shared.pem;\n  }\n}\n",
    );

    let sources = collect(&stack, &CertConfig::default());

    assert_eq!(sources.targets.len(), 1);
    assert_eq!(
        sources.targets[0].hosts,
        vec!["a.test".to_string(), "b.test".to_string()]
    );
}

#[test]
fn 配置登记的证书进入同一份清单() {
    let dir = support::tempdir();
    let stack = stack(dir.path(), "events {}\nhttp {}\n");
    let settings = CertConfig {
        warn_days: 15,
        entries: vec![CertEntry {
            name: "manual.test".to_string(),
            cert: dir.path().join("manual.pem"),
            key: Some(dir.path().join("manual.key")),
            hosts: vec!["manual.test".to_string()],
        }],
    };

    let sources = collect(&stack, &settings);

    assert_eq!(sources.targets.len(), 1);
    assert_eq!(sources.targets[0].source, Origin::Config);
    assert!(sources.targets[0].origin.contains("daemon.certs.entries"));
}

#[test]
fn 配置段拒绝越界阈值与重复名称() {
    let dir = support::tempdir();
    let bad_days = CertConfig {
        warn_days: 0,
        entries: Vec::new(),
    };
    assert!(bad_days.validate().is_err());

    let entry = CertEntry {
        name: "same".to_string(),
        cert: dir.path().join("a.pem"),
        key: None,
        hosts: Vec::new(),
    };
    let duplicated = CertConfig {
        warn_days: 30,
        entries: vec![entry.clone(), entry],
    };
    assert!(duplicated.validate().is_err());

    let empty_cert = CertConfig {
        warn_days: 30,
        entries: vec![CertEntry {
            name: "empty".to_string(),
            cert: PathBuf::new(),
            key: None,
            hosts: Vec::new(),
        }],
    };
    assert!(empty_cert.validate().is_err());
}
