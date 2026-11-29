//! 前端资源应答：命中、校验复用、缺失与页面回落四条路径。

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, StatusCode};
use gugu_server::assets;

fn request(uri: &str) -> Request {
    Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("请求合法")
}

async fn body_text(response: axum::response::Response) -> String {
    let bytes = to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("读出正文");
    String::from_utf8_lossy(&bytes).to_string()
}

#[tokio::test]
async fn 样式表命中时带上类型与校验头() {
    let response = assets::serve(&request("/css/views.css"));

    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert_eq!(content_type, "text/css; charset=utf-8");
    assert!(response.headers().contains_key(header::ETAG));
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-cache"
    );
    assert!(body_text(response).await.contains(".web-tls-item"));
}

#[tokio::test]
async fn 带上校验值时不重复传输() {
    let first = assets::serve(&request("/css/views.css"));
    let etag = first
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let mut second = request("/css/views.css");
    second.headers_mut().insert(
        header::IF_NONE_MATCH,
        etag.parse().expect("校验值可作请求头"),
    );
    let response = assets::serve(&second);

    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(body_text(response).await.is_empty());
}

#[tokio::test]
async fn 缺失的脚本与样式返回未找到() {
    for uri in ["/css/app.css", "/js/legacy.js"] {
        let response = assets::serve(&request(uri));
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        assert!(!body_text(response).await.contains("<!DOCTYPE"), "{uri}");
    }
}

#[tokio::test]
async fn 页面路径回落到首页() {
    for uri in ["/", "/processes", "/dbstack/detail"] {
        let response = assets::serve(&request(uri));
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert!(body_text(response).await.contains("<!DOCTYPE"), "{uri}");
    }
}
