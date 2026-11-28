// 分片上传会话、取消与下载。

use super::*;

/// 每次请求都消费一个 Router，这里统一克隆。
async fn put_chunk(
    app: axum::Router,
    id: &str,
    offset: u64,
    path: &std::path::Path,
    body: &str,
) -> (StatusCode, String) {
    let resp = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!(
                    "/api/v1/fs/upload/session/{id}?offset={offset}&path={}",
                    encode(path)
                ))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    (status, text_of(resp).await)
}

async fn begin_session(
    app: &axum::Router,
    target: &std::path::Path,
    size: u64,
) -> serde_json::Value {
    let resp = send_json(
        app.clone(),
        "POST",
        &format!("/api/v1/fs/upload/session?path={}", encode(target)),
        serde_json::json!({ "path": uri_path(target), "size": size }),
    )
    .await;
    let status = resp.status();
    let text = text_of(resp).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    serde_json::from_str(&text).expect("会话 JSON")
}

#[tokio::test]
async fn chunked_upload_assembles_the_file_and_cleans_up() {
    let root = tempdir();
    let target = root.path().join("big.bin");
    let app = app_with(root.path(), true);
    let session = begin_session(&app, &target, 11).await;
    let id = session["id"].as_str().expect("会话编号").to_string();
    assert_eq!(session["offset"], 0);

    let (status, body) = put_chunk(app.clone(), &id, 0, &target, "hello ").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = put_chunk(app.clone(), &id, 6, &target, "world").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"offset\":11"), "{body}");

    let finish = send_json(
        app.clone(),
        "POST",
        &format!("/api/v1/fs/upload/session/{id}/finish"),
        serde_json::json!({}),
    )
    .await;
    let status = finish.status();
    let text = text_of(finish).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(
        std::fs::read(&target).expect("完成后的文件"),
        b"hello world"
    );
    assert!(!has_leftovers(root.path()), "临时文件应随完成一起消失");
}

#[tokio::test]
async fn chunk_with_a_wrong_offset_is_rejected_without_writing() {
    let root = tempdir();
    let target = root.path().join("big.bin");
    let app = app_with(root.path(), true);
    let session = begin_session(&app, &target, 11).await;
    let id = session["id"].as_str().expect("会话编号").to_string();

    let (status, _) = put_chunk(app.clone(), &id, 0, &target, "hello ").await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = put_chunk(app.clone(), &id, 3, &target, "xxx").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("偏移不匹配"), "{body}");

    // 偏移没被推进，后面的分片照旧接在 6 字节之后。
    let (status, _) = put_chunk(app.clone(), &id, 6, &target, "world").await;
    assert_eq!(status, StatusCode::OK);
    let finish = send_json(
        app.clone(),
        "POST",
        &format!("/api/v1/fs/upload/session/{id}/finish"),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(finish.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read(&target).expect("完成后的文件"),
        b"hello world"
    );
}

#[tokio::test]
async fn a_chunk_session_reports_its_offset_for_resuming() {
    let root = tempdir();
    let target = root.path().join("big.bin");
    let app = app_with(root.path(), true);
    let session = begin_session(&app, &target, 0).await;
    let id = session["id"].as_str().expect("会话编号").to_string();
    let (status, _) = put_chunk(app.clone(), &id, 0, &target, "abc").await;
    assert_eq!(status, StatusCode::OK);

    let resp = send_get(app.clone(), &format!("/api/v1/fs/upload/session/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let view: serde_json::Value = serde_json::from_str(&text_of(resp).await).expect("会话 JSON");
    assert_eq!(view["offset"], 3);
    assert_eq!(view["path"].as_str(), Some(uri_path(&target).as_str()));
}

#[tokio::test]
async fn aborting_a_session_removes_the_partial_file() {
    let root = tempdir();
    let target = root.path().join("big.bin");
    let app = app_with(root.path(), true);
    let session = begin_session(&app, &target, 11).await;
    let id = session["id"].as_str().expect("会话编号").to_string();
    put_chunk(app.clone(), &id, 0, &target, "hello").await;

    let resp = send_delete(app.clone(), &format!("/api/v1/fs/upload/session/{id}")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!target.exists(), "放弃后目标不该出现");
    assert!(!has_leftovers(root.path()), "临时文件应被删掉");
}

#[tokio::test]
async fn chunk_sessions_respect_read_only_and_the_whitelist() {
    let root = tempdir();
    let outside = tempdir();
    let target = root.path().join("big.bin");

    let read_only = send_json(
        app_with(root.path(), false),
        "POST",
        &format!("/api/v1/fs/upload/session?path={}", encode(&target)),
        serde_json::json!({ "path": uri_path(&target), "size": 1 }),
    )
    .await;
    assert_eq!(read_only.status(), StatusCode::FORBIDDEN);

    let escaped = send_json(
        app_with(root.path(), true),
        "POST",
        &format!(
            "/api/v1/fs/upload/session?path={}",
            encode(&outside.path().join("x.bin"))
        ),
        serde_json::json!({ "path": uri_path(&outside.path().join("x.bin")), "size": 1 }),
    )
    .await;
    assert_eq!(escaped.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn download_streams_the_file_with_its_name() {
    let root = tempdir();
    let target = root.path().join("报表.csv");
    std::fs::write(&target, "a,b\n1,2\n").expect("写文件");

    let resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/download?path={}", encode(&target)),
    )
    .await;

    assert_eq!(resp.status(), StatusCode::OK);
    let disposition = resp
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .expect("应带下载文件名");
    assert!(disposition.contains("filename*=UTF-8''"), "{disposition}");
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .expect("读取下载内容");
    assert_eq!(&bytes[..], "a,b\n1,2\n".as_bytes());
}
