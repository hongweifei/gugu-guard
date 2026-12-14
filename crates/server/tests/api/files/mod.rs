// 文件管理接口测试：共享装配在 mod.rs，动作按浏览、归档、上传分文件。

use super::support::*;

pub(crate) fn app_with_root(root: &std::path::Path) -> axum::Router {
    app_with(root, false)
}

pub(crate) fn app_with(root: &std::path::Path, writable: bool) -> axum::Router {
    let config = AppConfig::default();
    let shared = gugu_core::manager::start(&config, None);
    build_router_with_fs(shared, None, None, vec![root.to_path_buf()], writable)
}

/// 带上传上限的装配：`limit_bytes` 为 0 表示不限制。
pub(crate) fn app_with_limit(
    root: &std::path::Path,
    writable: bool,
    limit_bytes: u64,
) -> axum::Router {
    let config = AppConfig::default();
    let shared = gugu_core::manager::start(&config, None);
    build_router_with_fs_and_limit(
        shared,
        None,
        None,
        vec![root.to_path_buf()],
        writable,
        limit_bytes,
    )
}

/// URI 里只放正斜杠：Windows 的反斜杠不是合法 URI 字符。
pub(crate) fn uri_path(path: &std::path::Path) -> String {
    path.display().to_string().replace('\\', "/")
}

pub(crate) fn encode(path: &std::path::Path) -> String {
    uri_path(path)
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('?', "%3F")
        .replace('+', "%2B")
}

pub(crate) async fn send_json(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: serde_json::Value,
) -> axum::http::Response<Body> {
    app.oneshot(
        Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).expect("序列化请求体")))
            .unwrap(),
    )
    .await
    .unwrap()
}

pub(crate) async fn text_of(resp: axum::http::Response<Body>) -> String {
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .expect("读取响应体");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 目录里是否还留着传输中转文件。
pub(crate) fn has_leftovers(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir)
        .expect("读目录")
        .flatten()
        .any(|item| {
            item.file_name()
                .to_string_lossy()
                .starts_with(gugu_core::fs::TEMP_PREFIX)
        })
}
mod archive;
mod browse;
mod upload;
