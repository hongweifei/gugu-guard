//! 证书解析与巡检：用自签证书覆盖有效期、域名、私钥配对与链完整性四类结论。

use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use rcgen::{CertificateParams, KeyPair};

use super::support;
use crate::cert::{
    self, collect, covers, inspect, plan, store, AcmeConfig, AcmeOrder, CertConfig, CertEntry,
    Issued, Level, Origin, Target,
};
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
        acme: AcmeConfig::default(),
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
        acme: AcmeConfig::default(),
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
        acme: AcmeConfig::default(),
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
        acme: AcmeConfig::default(),
    };
    assert!(empty_cert.validate().is_err());
}

fn acme_order(dir: &Path, name: &str, cert: &str) -> AcmeOrder {
    AcmeOrder {
        name: name.to_string(),
        domains: vec![format!("{name}.test")],
        cert: dir.join(cert),
        key: dir.join(format!("{name}.key")),
        webroot: Some(dir.to_path_buf()),
    }
}

#[test]
fn 续期计划按剩余天数判断() {
    let dir = support::tempdir();
    let (fresh, _) = self_signed(&["fresh.test"], -1, 90);
    let (soon, _) = self_signed(&["soon.test"], -1, 10);
    write(dir.path(), "fresh.pem", &fresh);
    write(dir.path(), "soon.pem", &soon);

    let settings = AcmeConfig {
        enabled: true,
        orders: vec![
            acme_order(dir.path(), "missing", "missing.pem"),
            acme_order(dir.path(), "fresh", "fresh.pem"),
            acme_order(dir.path(), "soon", "soon.pem"),
        ],
        ..AcmeConfig::default()
    };

    let items = plan(&settings, now());

    assert_eq!(items.len(), 3);
    assert!(items[0].due, "没有证书应列入计划");
    assert!(items[0].days_left.is_none());
    assert!(!items[1].due, "90 天后到期不该续");
    assert_eq!(items[1].days_left, Some(90));
    assert!(items[2].due, "10 天后到期应进入续期窗口");
}

#[test]
fn 签发结果落盘时保留上一份备份() {
    let dir = support::tempdir();
    write(dir.path(), "site.crt", "old-cert");
    write(dir.path(), "site.key", "old-key");
    let order = AcmeOrder {
        name: "site".to_string(),
        domains: vec!["site.test".to_string()],
        cert: dir.path().join("site.crt"),
        key: dir.path().join("site.key"),
        webroot: None,
    };
    let issued = Issued {
        cert_pem: "new-cert".to_string(),
        key_pem: "new-key".to_string(),
        leftovers: Vec::new(),
    };

    store(&order, &issued).expect("写入失败");

    assert_eq!(std::fs::read_to_string(&order.cert).unwrap(), "new-cert");
    assert_eq!(std::fs::read_to_string(&order.key).unwrap(), "new-key");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("site.crt.gugu-bak")).unwrap(),
        "old-cert"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("site.key.gugu-bak")).unwrap(),
        "old-key"
    );
}

/// 私钥已换成新内容、证书写入失败时，必须恢复旧私钥，不能留下不匹配的一对。
#[test]
fn 证书写入失败时恢复旧私钥() {
    let dir = support::tempdir();
    write(dir.path(), "site.key", "old-key");
    // 证书路径被目录占住，替换必然失败。
    std::fs::create_dir_all(dir.path().join("site.crt")).expect("建目录");
    let order = AcmeOrder {
        name: "site".to_string(),
        domains: vec!["site.test".to_string()],
        cert: dir.path().join("site.crt"),
        key: dir.path().join("site.key"),
        webroot: None,
    };
    let issued = Issued {
        cert_pem: "new-cert".to_string(),
        key_pem: "new-key".to_string(),
        leftovers: Vec::new(),
    };

    let error = store(&order, &issued).expect_err("证书写入应失败");
    assert!(error.contains("已恢复原私钥"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&order.key).expect("读回私钥"),
        "old-key",
        "失败后私钥必须回到旧内容"
    );
}

#[test]
fn 配置段拒绝带通配符的域名() {
    let dir = support::tempdir();
    let settings = CertConfig {
        warn_days: 30,
        entries: Vec::new(),
        acme: AcmeConfig {
            enabled: true,
            orders: vec![AcmeOrder {
                name: "wild".to_string(),
                domains: vec!["*.example.test".to_string()],
                cert: dir.path().join("wild.pem"),
                key: dir.path().join("wild.key"),
                webroot: Some(dir.path().to_path_buf()),
            }],
            ..AcmeConfig::default()
        },
    };

    let error = settings.validate().expect_err("通配符应被拒绝");
    assert!(error.to_string().contains("DNS-01"), "{error}");
}

// ── ACME 流程：本地假目录，验证订单、挑战文件与下载 ──────────────

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};

/// 假 ACME 目录：只维护一个订单，足够验证客户端的状态机与挑战落盘。
struct FakeAcme {
    base: String,
    domain: String,
    webroot: PathBuf,
    cert_pem: String,
    /// 收到挑战时读到的文件内容，用来确认客户端写对了位置与内容。
    challenge_body: Mutex<Option<String>>,
    order: Mutex<&'static str>,
}

/// 带上 Replay-Nonce，按需补 Location 与状态码。
fn reply(status: StatusCode, location: Option<String>, body: serde_json::Value) -> Response {
    let mut response = Json(body).into_response();
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert("Replay-Nonce", HeaderValue::from_static("fake-nonce"));
    if let Some(location) = location {
        if let Ok(value) = HeaderValue::from_str(&location) {
            headers.insert("Location", value);
        }
    }
    response
}

async fn directory(State(state): State<Arc<FakeAcme>>) -> Response {
    reply(
        StatusCode::OK,
        None,
        serde_json::json!({
            "newNonce": format!("{}/new-nonce", state.base),
            "newAccount": format!("{}/new-account", state.base),
            "newOrder": format!("{}/new-order", state.base),
        }),
    )
}

async fn new_nonce() -> Response {
    reply(StatusCode::OK, None, serde_json::json!({}))
}

async fn new_account(State(state): State<Arc<FakeAcme>>) -> Response {
    reply(
        StatusCode::CREATED,
        Some(format!("{}/acct/1", state.base)),
        serde_json::json!({ "status": "valid", "contact": [] }),
    )
}

async fn new_order(State(state): State<Arc<FakeAcme>>) -> Response {
    reply(
        StatusCode::CREATED,
        Some(format!("{}/order/1", state.base)),
        serde_json::json!({
            "status": "pending",
            "identifiers": [{ "type": "dns", "value": state.domain }],
            "authorizations": [format!("{}/authz/1", state.base)],
            "finalize": format!("{}/order/1/finalize", state.base),
        }),
    )
}

async fn authz(State(state): State<Arc<FakeAcme>>) -> Response {
    reply(
        StatusCode::OK,
        None,
        serde_json::json!({
            "status": "pending",
            "identifier": { "type": "dns", "value": state.domain },
            "challenges": [{
                "type": "http-01",
                "url": format!("{}/challenge/1", state.base),
                "token": "tok-abc",
                "status": "pending",
            }],
            "wildcard": false,
        }),
    )
}

/// 挑战通知书：读客户端写在 webroot 的文件，记录内容并把订单推进到 ready。
async fn challenge(State(state): State<Arc<FakeAcme>>) -> Response {
    let path = state
        .webroot
        .join(".well-known")
        .join("acme-challenge")
        .join("tok-abc");
    if let Ok(text) = std::fs::read_to_string(&path) {
        *state.challenge_body.lock().expect("锁") = Some(text);
    }
    *state.order.lock().expect("锁") = "ready";
    reply(
        StatusCode::OK,
        None,
        serde_json::json!({
            "type": "http-01",
            "url": format!("{}/challenge/1", state.base),
            "token": "tok-abc",
            "status": "valid",
        }),
    )
}

async fn order(State(state): State<Arc<FakeAcme>>) -> Response {
    let status = *state.order.lock().expect("锁");
    let mut body = serde_json::json!({
        "status": status,
        "identifiers": [{ "type": "dns", "value": state.domain }],
        "authorizations": [format!("{}/authz/1", state.base)],
        "finalize": format!("{}/order/1/finalize", state.base),
    });
    if status == "valid" {
        body["certificate"] = serde_json::json!(format!("{}/cert/1", state.base));
    }
    reply(StatusCode::OK, None, body)
}

async fn finalize(State(state): State<Arc<FakeAcme>>) -> Response {
    *state.order.lock().expect("锁") = "valid";
    reply(
        StatusCode::OK,
        None,
        serde_json::json!({
            "status": "valid",
            "identifiers": [{ "type": "dns", "value": state.domain }],
            "authorizations": [format!("{}/authz/1", state.base)],
            "finalize": format!("{}/order/1/finalize", state.base),
            "certificate": format!("{}/cert/1", state.base),
        }),
    )
}

async fn certificate(State(state): State<Arc<FakeAcme>>) -> Response {
    (
        StatusCode::OK,
        [("Replay-Nonce", "fake-nonce")],
        state.cert_pem.clone(),
    )
        .into_response()
}

#[tokio::test]
async fn acme_订单流程在本地假目录走通() {
    let dir = support::tempdir();
    let webroot = dir.path().join("www");
    std::fs::create_dir_all(&webroot).expect("建站点根目录");
    let (cert_pem, _) = self_signed(&["site.test"], -1, 90);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("监听本地端口");
    let base = format!("http://{}", listener.local_addr().expect("端口"));
    let state = Arc::new(FakeAcme {
        base: base.clone(),
        domain: "site.test".to_string(),
        webroot: webroot.clone(),
        cert_pem: cert_pem.clone(),
        challenge_body: Mutex::new(None),
        order: Mutex::new("pending"),
    });

    let app = Router::new()
        .route("/directory", get(directory))
        .route("/new-nonce", any(new_nonce))
        .route("/new-account", post(new_account))
        .route("/new-order", post(new_order))
        .route("/authz/1", post(authz))
        .route("/challenge/1", post(challenge))
        .route("/order/1", post(order))
        .route("/order/1/finalize", post(finalize))
        .route("/cert/1", post(certificate))
        .with_state(state.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("假 ACME 服务");
    });

    let state_dir = dir.path().join("state");
    let settings = AcmeConfig {
        directory: format!("{base}/directory"),
        webroot: Some(webroot.clone()),
        ..AcmeConfig::default()
    };
    let order = AcmeOrder {
        name: "site".to_string(),
        domains: vec!["site.test".to_string()],
        cert: dir.path().join("out").join("cert.pem"),
        key: dir.path().join("out").join("key.pem"),
        webroot: None,
    };

    let issued = {
        // 假目录走明文 HTTP，默认客户端只接受 HTTPS，这里换成明文 hyper 客户端。
        let plain =
            hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                .build(hyper_util::client::legacy::connect::HttpConnector::new());
        let builder = instant_acme::Account::builder_with_http(Box::new(plain));
        crate::cert::issue_with(&settings, &order, &state_dir, builder)
            .await
            .expect("签发应成功")
    };

    assert!(issued.cert_pem.contains("BEGIN CERTIFICATE"));
    assert!(issued.key_pem.contains("PRIVATE KEY"));
    assert!(
        state.challenge_body.lock().expect("锁").is_some(),
        "假目录应当读到挑战文件"
    );
    assert!(state_dir.join("account.json").is_file(), "账户凭据应落盘");
    assert!(
        !webroot
            .join(".well-known")
            .join("acme-challenge")
            .join("tok-abc")
            .exists(),
        "挑战文件应在签发后清理"
    );
    assert!(issued.leftovers.is_empty(), "{:?}", issued.leftovers);

    server.abort();
}
