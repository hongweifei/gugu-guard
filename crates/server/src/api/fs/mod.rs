//! 文件管理接口：列出、预览、下载、上传、保存、新建、改名、复制与删除。
//!
//! 路径统一由 `gugu_core::fs::Scope` 解析与约束：越界与只读返回 403，不存在返回 404，
//! 参数不合法返回 400。列表与写操作放到阻塞线程池，避免大目录或递归复制占住运行时。
//! 写操作由审计中间件统一记录。

mod archive;
mod read;
mod relay;
mod session;
mod types;
mod unpack;
mod upload;
mod write;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use gugu_core::error::GuguError;
use gugu_core::fs::Scope;

use super::failure;
use crate::state::AppState;

use archive::archive_fs;
use read::{download_fs, read_fs};
use relay::transfer_fs;
use session::{abort_fs, begin_fs, chunk_fs, finish_fs, session_fs};
use types::{FsRoots, FsSuccess, PathQuery};
use unpack::extract_fs;
use upload::upload_fs;
use write::{copy_fs, mkdir_fs, remove_fs, rename_fs, touch_fs, write_fs};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/fs/roots", get(roots_fs))
        .route("/api/v1/fs/list", get(list_fs))
        .route("/api/v1/fs/stat", get(stat_fs))
        .route("/api/v1/fs/read", get(read_fs))
        .route("/api/v1/fs/download", get(download_fs))
        .route("/api/v1/fs/archive", get(archive_fs))
        .route("/api/v1/fs/upload", post(upload_fs))
        .route("/api/v1/fs/upload/session", post(begin_fs))
        .route(
            "/api/v1/fs/upload/session/{id}",
            get(session_fs).put(chunk_fs).delete(abort_fs),
        )
        .route("/api/v1/fs/upload/session/{id}/finish", post(finish_fs))
        .route("/api/v1/fs/write", put(write_fs))
        .route("/api/v1/fs/extract", post(extract_fs))
        .route("/api/v1/fs/mkdir", post(mkdir_fs))
        .route("/api/v1/fs/touch", post(touch_fs))
        .route("/api/v1/fs/rename", post(rename_fs))
        .route("/api/v1/fs/transfer", post(transfer_fs))
        .route("/api/v1/fs/copy", post(copy_fs))
        .route("/api/v1/fs", delete(remove_fs))
}

/// 根目录清单：前端据此渲染根切换；空列表表示没有配置白名单。
async fn roots_fs(State(state): State<AppState>) -> Response {
    let roots = state.fs.roots().iter().map(|root| forward(root)).collect();
    Json(FsRoots {
        roots,
        writable: state.fs.writable(),
    })
    .into_response()
}

async fn list_fs(State(state): State<AppState>, Query(query): Query<PathQuery>) -> Response {
    let scope = state.fs.clone();
    let target = query
        .path
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| forward(&scope.default_dir()));
    match run(scope, move |scope| gugu_core::fs::list(scope, &target)).await {
        Ok(listing) => Json(listing).into_response(),
        Err(error) => failure(error),
    }
}

async fn stat_fs(State(state): State<AppState>, Query(query): Query<PathQuery>) -> Response {
    let Some(target) = query.path.filter(|path| !path.trim().is_empty()) else {
        return failure(GuguError::InvalidPath("缺少 path 参数".to_string()));
    };
    match run(state.fs.clone(), move |scope| {
        gugu_core::fs::stat(scope, &target)
    })
    .await
    {
        Ok(entry) => Json(entry).into_response(),
        Err(error) => failure(error),
    }
}

/// 把同步文件操作移到阻塞线程池。
pub(super) async fn run<T, F>(scope: Scope, job: F) -> gugu_core::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Scope) -> gugu_core::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || job(&scope))
        .await
        .map_err(|error| GuguError::InvalidPath(format!("文件操作被中断: {error}")))?
}

pub(super) fn success(message: impl Into<String>, path: impl Into<String>) -> Response {
    Json(FsSuccess::new(message, path)).into_response()
}

pub(super) fn forward(path: &std::path::Path) -> String {
    gugu_core::config::path_to_forward_slashes(path)
}

/// `Content-Disposition`：ASCII 兜底名 + RFC 5987 的 UTF-8 名，中文文件名不乱码。
pub(super) fn disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_graphic() || ch == ' ' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        fallback.replace('"', "_"),
        encode_component(name)
    )
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_keeps_the_chinese_name_in_the_extended_field() {
        let value = disposition("日志 2026.log");
        assert!(value.starts_with("attachment; filename=\""));
        assert!(value.contains("filename*=UTF-8''"));
        assert!(value.contains("%E6%97%A5%E5%BF%97"), "{value}");

        // ASCII 兜底名只保留 ASCII 图形字符，中文在这里退化成下划线。
        let fallback = value
            .split("filename=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("应带 ASCII 兜底名");
        assert!(fallback.is_ascii(), "{fallback}");
        assert!(fallback.contains('_'), "{fallback}");

        // 文件名里的引号会破坏头部语法，兜底名要把它替换掉。
        let quoted = disposition("a\"b.txt");
        assert!(
            quoted.contains("filename=\"a_b.txt\""),
            "兜底名里的引号应替换成下划线: {quoted}"
        );
    }
}
