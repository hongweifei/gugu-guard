//! 前端资源：编译期嵌入 `web/` 目录，按内容哈希给出 ETag。

use std::hash::{Hash, Hasher};
use std::path::Path;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/"]
pub struct WebAssets;

/// 应答一条静态资源请求。
///
/// 命中嵌入文件就返回文件本身；未命中时，页面导航（路径不带扩展名）回落 `index.html`，
/// 取文件的请求如实返回 404 —— 把页面当作样式表或脚本交出去会让浏览器静默丢样式。
pub fn serve(req: &Request) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = WebAssets::get(path) {
        return file_response(path, &file.data, req);
    }
    if Path::new(path).extension().is_none() {
        if let Some(file) = WebAssets::get("index.html") {
            return file_response("index.html", &file.data, req);
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

/// 每次使用前向服务端校验，内容变了立刻拿到新文件，没变回 304。
fn file_response(path: &str, data: &[u8], req: &Request) -> Response {
    let etag = etag_of(data);
    let fresh = req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == etag);
    if fresh {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, &etag)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::empty())
            .expect("304 响应头合法");
    }

    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let content_type = if mime.type_() == mime_guess::mime::TEXT {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_string()
    };
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ETAG, &etag)
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(data.to_vec()))
        .expect("静态资源响应头合法")
}

fn etag_of(data: &[u8]) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    format!("\"{:x}\"", hasher.finish())
}
