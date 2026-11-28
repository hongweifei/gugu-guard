// 日志的读取、清空与打包下载。

use super::support::*;

// ── GET /api/v1/processes/:name/logs ─────────────────────────

mod get_logs {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_get(make_app(), "/api/v1/processes/nonexistent/logs?lines=50").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── DELETE /api/v1/processes/:name/logs ──────────────────────

mod clear_logs {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_delete(make_app(), "/api/v1/processes/nonexistent/logs").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── GET /api/v1/processes/:name/logs/download ────────────────

mod download_logs {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_get(make_app(), "/api/v1/processes/nonexistent/logs/download").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}
