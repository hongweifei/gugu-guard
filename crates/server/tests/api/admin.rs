// 守护进程自身的动作：停止、热重载与认证中间件。

use super::support::*;

// ── POST /api/v1/reload ──────────────────────────────────────

mod shutdown_endpoint {
    use super::*;

    #[tokio::test]
    async fn signals_daemon_shutdown_when_wired() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let shared = gugu_core::manager::start(&AppConfig::default(), None);
        let app = build_router_with_shutdown(shared, None, Some(tx));

        let resp = send_post(app, "/api/v1/shutdown").await;
        assert_eq!(resp.status(), StatusCode::OK, "接线时应返回 200");
        assert!(rx.try_recv().is_ok(), "应真的发出停止信号");
    }

    #[tokio::test]
    async fn reports_not_implemented_without_wiring() {
        // 未注入信号通道时不许假装成功（否则调用方会一直等进程退出）
        let resp = send_post(make_app(), "/api/v1/shutdown").await;
        assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED);
    }
}

mod reload_config {
    use super::*;

    #[tokio::test]
    async fn returns_server_error_without_config_path() {
        let resp = send_post(make_app(), "/api/v1/reload").await;
        assert_eq!(
            resp.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "无配置文件路径应返回 500"
        );
    }
}

// ── 认证中间件 ──────────────────────────────────────────────

mod auth_middleware {
    use super::*;

    #[tokio::test]
    async fn rejects_request_without_key() {
        let app = make_app_with_key(Some("secret-key".to_string()));
        let resp = send_get(app, "/api/v1/processes").await;

        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "无 key 应返回 401");
    }

    #[tokio::test]
    async fn accepts_valid_bearer_token() {
        let app = make_app_with_key(Some("secret-key".to_string()));
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/processes")
                    .header("Authorization", "Bearer secret-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(resp.status(), StatusCode::OK, "有效 Bearer 应返回 200");
    }

    #[tokio::test]
    async fn rejects_invalid_bearer_token() {
        let app = make_app_with_key(Some("secret-key".to_string()));
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/processes")
                    .header("Authorization", "Bearer wrong-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "错误 Bearer 应返回 401"
        );
    }

    #[tokio::test]
    async fn accepts_valid_token_in_query() {
        let app = make_app_with_key(Some("secret-key".to_string()));
        let resp = send_get(app, "/api/v1/processes?token=secret-key").await;

        assert_eq!(resp.status(), StatusCode::OK, "有效 query token 应返回 200");
    }
}
