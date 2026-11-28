// 运行状态与指标：健康检查、统计、Prometheus 文本。

use super::support::*;

// ── POST /api/v1/processes/:name/health ──────────────────────

mod health_check {
    use super::*;

    #[tokio::test]
    async fn returns_bad_request_when_not_configured() {
        let dir = tempdir();
        let app = make_app_with_dir(dir.path());
        create_process(app.clone(), "test-svc", "echo hello", false).await;

        let resp = send_post(app, "/api/v1/processes/test-svc/health").await;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "未配置健康检查应返回 400"
        );
    }
}

// ── GET /api/v1/stats ────────────────────────────────────────

mod get_stats {
    use super::*;

    #[tokio::test]
    async fn returns_ok_with_zero_counts() {
        let resp = send_get(make_app(), "/api/v1/stats").await;
        assert_eq!(resp.status(), StatusCode::OK, "空状态应返回 200");
    }
}

// ── GET /metrics ────────────────────────────────────────────

mod metrics_endpoint {
    use super::*;

    #[tokio::test]
    async fn rejects_without_auth() {
        let app = make_app_with_key(Some("secret-key".to_string()));
        let resp = send_get(app, "/metrics").await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "/metrics 需要认证");
    }

    #[tokio::test]
    async fn contains_gugu_processes_metric() {
        let resp = send_get(make_app(), "/metrics").await;
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(
            text.contains("gugu_processes "),
            "/metrics 应包含 gugu_processes 聚合指标"
        );
        assert!(
            text.contains("gugu_processes_running"),
            "/metrics 应包含 gugu_processes_running"
        );
        assert!(
            text.contains("gugu_process_status") || text.contains("gugu_processes 0"),
            "/metrics 应包含 gugu_process_status 或显示 0 个进程"
        );
    }
}
