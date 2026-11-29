//! 证书接口的集成测试：巡检汇总、扫描来源、续期入口的拒绝路径。
//!
//! 真机签发要公网域名与 80 端口，这里只覆盖接口层；订单流程由 core 的假 ACME 测试负责。

use std::path::{Path, PathBuf};

mod common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::middleware;
use common::tempdir;
use gugu_core::cert::{AcmeConfig, AcmeOrder, CertConfig, CertEntry};
use gugu_core::config::AppConfig;
use gugu_core::webstack::{InstanceConfig, WebStackConfig};
use gugu_server::state::AppState;
use rcgen::{CertificateParams, KeyPair};
use serde_json::Value;
use tower::ServiceExt;

// ── 测试辅助 ──────────────────────────────────────────────

fn self_signed(dir: &Path, host: &str) -> PathBuf {
    let key = KeyPair::generate().expect("生成密钥");
    let mut params = CertificateParams::new(vec![host.to_string()]).expect("构造证书参数");
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, host);
    let certificate = params.self_signed(&key).expect("签发自签证书");
    let path = dir.join(format!("{host}.pem"));
    std::fs::write(&path, certificate.pem()).expect("写证书");
    path
}

fn build_app(dir: &Path, webstack: WebStackConfig, certs: CertConfig) -> axum::Router {
    let shared = gugu_core::manager::start(&AppConfig::default(), Some(dir.join("gugu.toml")));
    let state = AppState::new(shared)
        .with_webstack(&webstack)
        .with_certs(certs, dir.join("state"));
    let protected = gugu_server::api::routes().layer(middleware::from_fn_with_state(
        state.clone(),
        gugu_server::api::auth_middleware,
    ));
    axum::Router::new().merge(protected).with_state(state)
}

async fn call(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(json) => {
            builder = builder.header("content-type", "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .oneshot(builder.body(body).expect("构造请求失败"))
        .await
        .expect("请求处理失败");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 256 * 1024)
        .await
        .expect("读取响应体失败");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn empty_stack() -> WebStackConfig {
    WebStackConfig {
        write: false,
        instances: Vec::new(),
    }
}

// ── 用例 ──────────────────────────────────────────────

#[tokio::test]
async fn 没有证书时返回空清单() {
    let dir = tempdir();
    let app = build_app(dir.path(), empty_stack(), CertConfig::default());

    let (status, body) = call(app, "GET", "/api/v1/certs", None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 0);
    assert_eq!(body["warn_days"], 30);
    assert_eq!(body["acme_enabled"], false);
}

#[tokio::test]
async fn 登记项进入巡检并给出结论() {
    let dir = tempdir();
    let cert_path = self_signed(dir.path(), "a.test");
    let certs = CertConfig {
        warn_days: 30,
        entries: vec![CertEntry {
            name: "a.test".to_string(),
            cert: cert_path,
            key: None,
            hosts: vec!["a.test".to_string()],
        }],
        acme: AcmeConfig::default(),
    };
    let app = build_app(dir.path(), empty_stack(), certs);

    let (status, body) = call(app, "GET", "/api/v1/certs", None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    let inspection = &body["inspections"][0];
    assert_eq!(inspection["name"], "a.test");
    assert_eq!(inspection["source"], "config");
    assert_eq!(inspection["ok"], true);
    assert_eq!(
        inspection["chains"][0]["certificates"][0]["san"][0],
        "a.test"
    );
}

#[tokio::test]
async fn nginx_配置里的证书也被扫到() {
    let dir = tempdir();
    let cert_path = self_signed(dir.path(), "scanned.test");
    let config = dir.path().join("nginx.conf");
    std::fs::write(
        &config,
        format!(
            "events {{}}\nhttp {{\n  server {{\n    listen 443 ssl;\n    server_name scanned.test;\n    ssl_certificate {};\n  }}\n}}\n",
            cert_path.display().to_string().replace('\\', "/")
        ),
    )
    .expect("写 nginx.conf");

    let stack = WebStackConfig {
        write: false,
        instances: vec![InstanceConfig {
            name: "edge".to_string(),
            kind: Some("nginx".to_string()),
            binary: Some(PathBuf::from("nginx")),
            config: Some(config),
            admin: None,
        }],
    };
    // 实例的可执行文件不存在时被跳过，这里换成一个真实存在的文件让实例有效。
    let mut stack = stack;
    stack.instances[0].binary = Some(std::env::current_exe().expect("当前测试进程"));

    let app = build_app(dir.path(), stack, CertConfig::default());
    let (status, body) = call(app, "GET", "/api/v1/certs", None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1, "{body}");
    assert_eq!(body["inspections"][0]["source"], "scan");
    assert_eq!(body["inspections"][0]["name"], "scanned.test");
}

#[tokio::test]
async fn 未启用自动续期时续期接口提示指定订单() {
    let dir = tempdir();
    let app = build_app(dir.path(), empty_stack(), CertConfig::default());

    let (status, body) = call(
        app,
        "POST",
        "/api/v1/certs/renew",
        Some(serde_json::json!({})),
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.to_string().contains("acme.enabled"), "{body}");
}

#[tokio::test]
async fn 未知订单返回未找到() {
    let dir = tempdir();
    let app = build_app(dir.path(), empty_stack(), CertConfig::default());

    let (status, body) = call(
        app,
        "POST",
        "/api/v1/certs/renew",
        Some(serde_json::json!({ "name": "ghost" })),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.to_string().contains("ghost"));
}

#[tokio::test]
async fn 续期计划把未签发订单列为到期() {
    let dir = tempdir();
    let certs = CertConfig {
        warn_days: 30,
        entries: Vec::new(),
        acme: AcmeConfig {
            enabled: false,
            orders: vec![AcmeOrder {
                name: "fresh".to_string(),
                domains: vec!["fresh.test".to_string()],
                cert: dir.path().join("live").join("cert.pem"),
                key: dir.path().join("live").join("key.pem"),
                webroot: Some(dir.path().to_path_buf()),
            }],
            ..AcmeConfig::default()
        },
    };
    let app = build_app(dir.path(), empty_stack(), certs);

    let (status, body) = call(app, "GET", "/api/v1/certs", None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["plan"][0]["name"], "fresh");
    assert_eq!(body["plan"][0]["due"], true);
    assert!(body["plan"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("还没有签发"));
}

#[tokio::test]
async fn 签发失败返回失败状态并带逐条结果() {
    let dir = tempdir();
    // webroot 指向不存在的目录：签发在联网之前就失败，测试不碰外网。
    let certs = CertConfig {
        acme: AcmeConfig {
            enabled: false,
            orders: vec![AcmeOrder {
                name: "broken".to_string(),
                domains: vec!["broken.test".to_string()],
                cert: dir.path().join("live").join("cert.pem"),
                key: dir.path().join("live").join("key.pem"),
                webroot: Some(dir.path().join("missing-webroot")),
            }],
            ..AcmeConfig::default()
        },
        ..CertConfig::default()
    };
    let app = build_app(dir.path(), empty_stack(), certs);

    let (status, body) = call(
        app,
        "POST",
        "/api/v1/certs/renew",
        Some(serde_json::json!({ "name": "broken" })),
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["outcomes"][0]["name"], "broken");
    assert_eq!(body["outcomes"][0]["ok"], false);
    let error = body["error"].as_str().expect("失败摘要");
    assert!(error.contains("broken"), "{error}");
    assert!(error.contains("webroot"), "{error}");
}
