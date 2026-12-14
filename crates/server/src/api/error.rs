//! 错误出口：`GuguError` 到 HTTP 响应的唯一映射。
//!
//! 状态码按变体给，正文保持一句话。handler 与各子模块统一调用 [`failure`]，
//! 不再各自 `match` 状态码——同一个错误不会因为写在哪个端点而换一种状态码。
//! 新增错误变体时只改本模块，编译器会提示补映射。

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use gugu_core::error::GuguError;
use gugu_core::Result;

use super::types::{ApiError, ApiSuccess};

/// 失败响应：状态码由 [`status_of`] 决定，正文是错误原文。
pub(crate) fn failure(error: GuguError) -> Response {
    let status = status_of(&error);
    (status, Json(ApiError::new(error.to_string()))).into_response()
}

/// 成功响应：只带一句话，供没有数据体的写操作使用。
pub(crate) fn ok(message: impl Into<String>) -> Response {
    Json(ApiSuccess {
        message: message.into(),
    })
    .into_response()
}

/// 写操作的结果：成功给一句话，失败走统一出口。
pub(crate) fn finish(result: Result<()>, message: &str) -> Response {
    match result {
        Ok(()) => ok(message),
        Err(error) => failure(error),
    }
}

/// 变体到状态码的唯一对应表。
fn status_of(error: &GuguError) -> StatusCode {
    use GuguError::{
        AlreadyRunning, BadRequest, ConfigError, ConfigInvalid, ConfigReadOnly, CyclicDependency,
        DbFailed, DbPathDenied, DbReadOnly, DbUnavailable, Internal, InvalidPath, Io, NotFound,
        NotRunning, PathDenied, PathRefused, ProcessNotFound, ReadOnly, StartFailed, TooLarge,
        Unauthorized, WebFailed, WebPathDenied, WebReadOnly,
    };

    match error {
        ProcessNotFound(_) | NotFound(_) => StatusCode::NOT_FOUND,
        AlreadyRunning(_) | NotRunning(_) | StartFailed(..) | ConfigError(_) | InvalidPath(_)
        | CyclicDependency(_) | BadRequest(_) => StatusCode::BAD_REQUEST,
        Unauthorized => StatusCode::UNAUTHORIZED,
        ReadOnly | ConfigReadOnly(_) | PathDenied(_) | PathRefused(_) | WebReadOnly
        | WebPathDenied(_) | DbReadOnly | DbPathDenied(_) => StatusCode::FORBIDDEN,
        // 请求体总量超过配置的上传上限：拒绝这次上传，临时文件由 handler 清理。
        TooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
        ConfigInvalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
        Internal(_) | Io(_) | WebFailed(_) | DbFailed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        // 本机缺客户端或凭据：这台机器暂时提供不了这项能力，补齐环境即可恢复。
        DbUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每一类错误一个代表：状态码变了就是契约变了。
    #[test]
    fn errors_map_to_one_status_code_each() {
        let cases = [
            (
                GuguError::ProcessNotFound("web".into()),
                StatusCode::NOT_FOUND,
            ),
            (GuguError::NotFound("没有".into()), StatusCode::NOT_FOUND),
            (
                GuguError::AlreadyRunning("web".into()),
                StatusCode::BAD_REQUEST,
            ),
            (GuguError::NotRunning("web".into()), StatusCode::BAD_REQUEST),
            (
                GuguError::StartFailed("web".into(), "权限".into()),
                StatusCode::BAD_REQUEST,
            ),
            (
                GuguError::ConfigError("坏配置".into()),
                StatusCode::BAD_REQUEST,
            ),
            (
                GuguError::InvalidPath("路径".into()),
                StatusCode::BAD_REQUEST,
            ),
            (
                GuguError::CyclicDependency("a → b".into()),
                StatusCode::BAD_REQUEST,
            ),
            (
                GuguError::BadRequest("缺少 path".into()),
                StatusCode::BAD_REQUEST,
            ),
            (
                GuguError::Internal("缺少配置文件路径".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (GuguError::Unauthorized, StatusCode::UNAUTHORIZED),
            (GuguError::ReadOnly, StatusCode::FORBIDDEN),
            (
                GuguError::ConfigReadOnly("监听地址对外且没有 API Key".into()),
                StatusCode::FORBIDDEN,
            ),
            (GuguError::PathDenied("/etc".into()), StatusCode::FORBIDDEN),
            (
                GuguError::PathRefused("远端拒绝".into()),
                StatusCode::FORBIDDEN,
            ),
            (GuguError::WebReadOnly, StatusCode::FORBIDDEN),
            (
                GuguError::WebPathDenied("/etc".into()),
                StatusCode::FORBIDDEN,
            ),
            (
                GuguError::ConfigInvalid("语法".into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                GuguError::Io(std::io::Error::other("磁盘")),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                GuguError::WebFailed("nginx -t 失败".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                GuguError::TooLarge("上传超过上限 1 MiB".into()),
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
            (GuguError::DbReadOnly, StatusCode::FORBIDDEN),
            (
                GuguError::DbPathDenied("/etc".into()),
                StatusCode::FORBIDDEN,
            ),
            (
                GuguError::DbFailed("mysqldump 失败".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                GuguError::DbUnavailable("没有 psql 客户端".into()),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ];
        for (error, want) in cases {
            assert_eq!(failure(error).status(), want);
        }
    }

    #[test]
    fn success_carries_the_sentence() {
        let response = ok("进程已启动");
        assert_eq!(response.status(), StatusCode::OK);
    }
}
