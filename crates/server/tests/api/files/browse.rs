// 列出目录、白名单边界、读取与写入、整包上传。

use super::*;

#[tokio::test]
async fn lists_the_current_directory() {
    let resp = send_get(make_app(), "/api/v1/fs/list").await;
    assert_eq!(resp.status(), StatusCode::OK, "列出当前目录应返回 200");
    let body = text_of(resp).await;
    assert!(body.contains("\"entries\""), "{body}");
    assert!(body.contains("\"writable\":false"), "缺省为只读: {body}");
}

#[tokio::test]
async fn missing_path_is_not_found() {
    let resp = send_get(
        make_app(),
        "/api/v1/fs/list?path=/nonexistent/path/that/does/not/exist",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn allows_a_directory_inside_the_root() {
    let root = tempdir();
    let inside = root.path().join("inside");
    std::fs::create_dir_all(&inside).expect("创建子目录失败");

    let resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/list?path={}", encode(&inside)),
    )
    .await;

    assert_eq!(resp.status(), StatusCode::OK, "白名单内的目录应放行");
}

#[tokio::test]
async fn rejects_a_directory_outside_the_root() {
    let root = tempdir();
    let outside = tempdir();

    let resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/list?path={}", encode(outside.path())),
    )
    .await;

    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "越界目录应返回 403");
}

#[tokio::test]
async fn defaults_to_the_first_root() {
    let root = tempdir();
    let resp = send_get(app_with_root(root.path()), "/api/v1/fs/list?path=").await;
    assert_eq!(resp.status(), StatusCode::OK, "缺省路径应落在第一个根目录");
}

#[tokio::test]
async fn sibling_with_a_shared_prefix_is_not_inside() {
    let parent = tempdir();
    let root = parent.path().join("data");
    let sibling = parent.path().join("data-x");
    std::fs::create_dir_all(&root).expect("创建根目录失败");
    std::fs::create_dir_all(&sibling).expect("创建兄弟目录失败");

    let resp = send_get(
        app_with_root(&root),
        &format!("/api/v1/fs/list?path={}", encode(&sibling)),
    )
    .await;

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "按路径分量比较，data-x 不在 data 之下"
    );
}

#[tokio::test]
async fn roots_reports_the_whitelist_and_write_mode() {
    let root = tempdir();
    let resp = send_get(app_with(root.path(), true), "/api/v1/fs/roots").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let text = text_of(resp).await;
    assert!(text.contains("\"writable\":true"), "{text}");
    assert!(
        text.to_lowercase()
            .contains(&uri_path(root.path()).to_lowercase()),
        "根目录清单应包含白名单路径: {text}"
    );
}

#[tokio::test]
async fn stat_and_touch_handle_a_single_file() {
    let root = tempdir();
    let file = root.path().join("empty.log");

    let touched = send_json(
        app_with(root.path(), true),
        "POST",
        "/api/v1/fs/touch",
        serde_json::json!({ "path": uri_path(&file) }),
    )
    .await;
    assert_eq!(
        touched.status(),
        StatusCode::OK,
        "{}",
        text_of(touched).await
    );
    assert_eq!(std::fs::metadata(&file).expect("文件应存在").len(), 0);

    let stat = send_get(
        app_with(root.path(), true),
        &format!("/api/v1/fs/stat?path={}", encode(&file)),
    )
    .await;
    assert_eq!(stat.status(), StatusCode::OK);
    let text = text_of(stat).await;
    assert!(text.contains("\"kind\":\"file\""), "{text}");
}

#[tokio::test]
async fn stat_without_a_path_is_a_bad_request() {
    let root = tempdir();
    let resp = send_get(app_with_root(root.path()), "/api/v1/fs/stat").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn read_only_mode_refuses_every_mutation() {
    let root = tempdir();
    let target = root.path().join("new-dir");
    let body = serde_json::json!({ "path": uri_path(&target) });

    let resp = send_json(app_with_root(root.path()), "POST", "/api/v1/fs/mkdir", body).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "只读模式返回 403");
    assert!(!target.exists());
    let text = text_of(resp).await;
    assert!(text.contains("fs_write"), "{text}");
}

#[tokio::test]
async fn creates_writes_copies_moves_and_deletes() {
    let root = tempdir();
    let folder = root.path().join("docs");
    let file = folder.join("a.txt");
    let copy = folder.join("b.txt");

    let created = send_json(
        app_with(root.path(), true),
        "POST",
        "/api/v1/fs/mkdir",
        serde_json::json!({ "path": uri_path(&folder) }),
    )
    .await;
    assert_eq!(
        created.status(),
        StatusCode::OK,
        "{}",
        text_of(created).await
    );

    let saved = send_json(
        app_with(root.path(), true),
        "PUT",
        "/api/v1/fs/write",
        serde_json::json!({ "path": uri_path(&file), "content": "你好", "create": true }),
    )
    .await;
    assert_eq!(saved.status(), StatusCode::OK, "{}", text_of(saved).await);

    let read = send_get(
        app_with(root.path(), true),
        &format!("/api/v1/fs/read?path={}", encode(&file)),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);
    let text = text_of(read).await;
    assert!(text.contains("你好"), "{text}");
    assert!(text.contains("\"encoding\":\"utf-8\""), "{text}");

    let copied = send_json(
        app_with(root.path(), true),
        "POST",
        "/api/v1/fs/copy",
        serde_json::json!({ "from": uri_path(&file), "to": uri_path(&copy) }),
    )
    .await;
    assert_eq!(copied.status(), StatusCode::OK, "{}", text_of(copied).await);

    let renamed = file.with_file_name("c.txt");
    let moved = send_json(
        app_with(root.path(), true),
        "POST",
        "/api/v1/fs/rename",
        serde_json::json!({ "from": uri_path(&file), "to": uri_path(&renamed) }),
    )
    .await;
    assert_eq!(moved.status(), StatusCode::OK, "{}", text_of(moved).await);

    let removed = send_delete(
        app_with(root.path(), true),
        &format!("/api/v1/fs?path={}&recursive=true", encode(&folder)),
    )
    .await;
    assert_eq!(
        removed.status(),
        StatusCode::OK,
        "{}",
        text_of(removed).await
    );
    assert!(!folder.exists());
}

#[tokio::test]
async fn uploads_the_request_body_to_the_target_path() {
    let root = tempdir();
    let target = root.path().join("uploaded.bin");
    let payload: Vec<u8> = (0..4096u32).map(|value| (value % 251) as u8).collect();

    let resp = app_with(root.path(), true)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/fs/upload?path={}", encode(&target)))
                .body(Body::from(payload.clone()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK, "{}", text_of(resp).await);
    assert_eq!(std::fs::read(&target).expect("上传后的文件"), payload);
}

#[tokio::test]
async fn upload_refuses_to_overwrite_without_the_flag() {
    let root = tempdir();
    let target = root.path().join("exists.txt");
    std::fs::write(&target, b"old").expect("写文件");

    let resp = app_with(root.path(), true)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/fs/upload?path={}", encode(&target)))
                .body(Body::from("new"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(std::fs::read(&target).expect("原文件仍在"), b"old");
}

#[tokio::test]
async fn mutations_outside_the_root_are_forbidden() {
    let root = tempdir();
    let outside = tempdir();
    let resp = send_json(
        app_with(root.path(), true),
        "POST",
        "/api/v1/fs/mkdir",
        serde_json::json!({ "path": uri_path(&outside.path().join("x")) }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(!outside.path().join("x").exists());
}
