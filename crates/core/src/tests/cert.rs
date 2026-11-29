//! 证书解析与巡检：用自签证书覆盖有效期、域名、私钥配对与链完整性四类结论。

use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use rcgen::{CertificateParams, KeyPair};

use super::support;
use crate::cert::{self, covers, inspect, Level, Origin, Target};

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
