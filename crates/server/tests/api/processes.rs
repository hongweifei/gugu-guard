// 进程的增删改查与启停：/api/v1/processes 各动作。

use super::support::*;

// ── GET /api/v1/processes ────────────────────────────────────

mod list_processes {
    use super::*;

    #[tokio::test]
    async fn returns_ok_with_empty_list() {
        let resp = send_get(make_app(), "/api/v1/processes").await;
        assert_eq!(resp.status(), StatusCode::OK, "空列表应返回 200");
    }
}

// ── GET /api/v1/processes/:name ──────────────────────────────

mod get_process {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_get(make_app(), "/api/v1/processes/nonexistent").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── POST /api/v1/processes/:name ─────────────────────────────

mod create_process {
    use super::*;

    #[tokio::test]
    async fn returns_created_for_valid_input() {
        let dir = tempdir();
        let app = make_app_with_dir(dir.path());

        let resp = create_process(app, "test-svc", "echo hello", false).await;
        assert_eq!(resp.status(), StatusCode::CREATED, "有效输入应返回 201");
    }

    #[tokio::test]
    async fn returns_bad_request_for_empty_command() {
        let dir = tempdir();
        let app = make_app_with_dir(dir.path());

        let resp = create_process(app, "bad", "   ", false).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "空命令应返回 400");
    }

    #[tokio::test]
    async fn returns_bad_request_for_duplicate() {
        let dir = tempdir();
        let app = make_app_with_dir(dir.path());

        let resp = create_process(app.clone(), "dup", "echo hello", false).await;
        assert_eq!(resp.status(), StatusCode::CREATED);

        let resp = create_process(app, "dup", "echo hello", false).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "重复名称应返回 400");
    }

    #[tokio::test]
    async fn process_appears_in_snapshot_after_creation() {
        let dir = tempdir();
        let (app, shared) = spawn_app_with_shared(dir.path());

        let resp = create_process(app, "my-svc", "echo hello", false).await;
        assert_eq!(resp.status(), StatusCode::CREATED);

        let info = shared.get_process_info("my-svc");
        assert!(info.is_some(), "创建后快照中应有该进程");
        assert_eq!(info.unwrap().name, "my-svc", "进程名应一致");
    }
}

// ── POST /api/v1/processes/:name/start ───────────────────────

mod start_process {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_post(make_app(), "/api/v1/processes/nonexistent/start").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── POST /api/v1/processes/:name/stop ────────────────────────

mod stop_process {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_post(make_app(), "/api/v1/processes/nonexistent/stop").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── POST /api/v1/processes/:name/restart ─────────────────────

mod restart_process {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_post(make_app(), "/api/v1/processes/nonexistent/restart").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── DELETE /api/v1/processes/:name ───────────────────────────

mod delete_process {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_delete(make_app(), "/api/v1/processes/nonexistent").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── GET /api/v1/processes/:name/config ───────────────────────

mod get_process_config {
    use super::*;

    #[tokio::test]
    async fn returns_not_found_for_unknown() {
        let resp = send_get(make_app(), "/api/v1/processes/nonexistent/config").await;
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "不存在的进程应返回 404"
        );
    }
}

// ── POST /api/v1/processes/:name：可选字段显式传 null ─────────

mod create_process_nullable_fields {
    use super::*;

    #[tokio::test]
    async fn accepts_explicit_nulls_from_cli_clients() {
        let dir = tempdir();
        let app = make_app_with_dir(dir.path());
        let body = serde_json::json!({
            "command": "ping",
            "args": [],
            "auto_start": false,
            "start_now": false,
            "log_format": null,
            "encoding": null,
            "stdout_log": null,
            "stderr_log": null,
            "cpu_max": null,
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/processes/nullable")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "log_format: null 应按默认值处理，CLI 未传格式时就是这种请求"
        );
        let saved = std::fs::read_to_string(dir.path().join("gugu.toml")).unwrap();
        assert!(
            saved.contains("log_format = \"auto\""),
            "落盘配置应写入默认的 auto 格式，实际:\n{saved}"
        );
        assert!(
            saved.contains("encoding = \"auto\""),
            "落盘配置应写入默认的 auto 编码，实际:\n{saved}"
        );
    }
}
