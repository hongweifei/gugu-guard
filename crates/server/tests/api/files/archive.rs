// 目录打包、单文件归档与解压。

use super::*;

#[tokio::test]
async fn archive_packs_a_directory_under_its_own_name() {
    let root = tempdir();
    let dir = root.path().join("demo");
    std::fs::create_dir_all(dir.join("sub")).expect("建目录");
    std::fs::write(dir.join("a.txt"), b"alpha").expect("写文件");
    std::fs::write(dir.join("sub/b.txt"), b"beta").expect("写文件");

    let resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/archive?path={}", encode(&dir)),
    )
    .await;
    let status = resp.status();
    if status != StatusCode::OK {
        panic!("{}", text_of(resp).await);
    }
    let disposition = resp
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .expect("应带归档文件名");
    assert!(disposition.contains("demo.zip"), "{disposition}");
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/zip")
    );

    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .expect("读取归档");
    let names = zip_names(&bytes);
    assert!(names.contains(&"demo/a.txt".to_string()), "{names:?}");
    assert!(names.contains(&"demo/sub/b.txt".to_string()), "{names:?}");
}

#[tokio::test]
async fn archive_can_flatten_the_top_directory() {
    let root = tempdir();
    let dir = root.path().join("demo");
    std::fs::create_dir_all(dir.join("sub")).expect("建目录");
    std::fs::write(dir.join("a.txt"), b"alpha").expect("写文件");
    std::fs::write(dir.join("sub/b.txt"), b"beta").expect("写文件");

    let resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/archive?path={}&flat=true", encode(&dir)),
    )
    .await;
    let status = resp.status();
    if status != StatusCode::OK {
        panic!("{}", text_of(resp).await);
    }
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .expect("读取归档");
    let names = zip_names(&bytes);
    assert!(names.contains(&"a.txt".to_string()), "{names:?}");
    assert!(names.contains(&"sub/b.txt".to_string()), "{names:?}");
    assert!(
        !names.iter().any(|name| name.starts_with("demo/")),
        "平铺打包不该带顶层目录: {names:?}"
    );
}

#[tokio::test]
async fn archive_packs_single_files_and_refuses_outside_paths() {
    let root = tempdir();
    let file = root.path().join("a.txt");
    std::fs::write(&file, b"a").expect("写文件");
    let outside = tempdir();

    let file_resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/archive?path={}", encode(&file)),
    )
    .await;
    let status = file_resp.status();
    if status != StatusCode::OK {
        panic!("{}", text_of(file_resp).await);
    }
    let disposition = file_resp
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .expect("应带归档文件名");
    assert!(disposition.contains("a.txt.zip"), "{disposition}");
    let bytes = axum::body::to_bytes(file_resp.into_body(), 1 << 20)
        .await
        .expect("读取归档");
    assert_eq!(
        zip_names(&bytes),
        vec!["a.txt".to_string()],
        "单个文件只成一个条目"
    );

    let outside_resp = send_get(
        app_with_root(root.path()),
        &format!("/api/v1/fs/archive?path={}", encode(outside.path())),
    )
    .await;
    assert_eq!(
        outside_resp.status(),
        StatusCode::FORBIDDEN,
        "越界目录应拒绝"
    );
}

/// 读出归档里的全部条目名，顺序按中央目录。
fn zip_names(bytes: &[u8]) -> Vec<String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).expect("读取 zip");
    (0..archive.len())
        .map(|index| {
            archive
                .by_index(index)
                .expect("条目可读")
                .name()
                .to_string()
        })
        .collect()
}

fn write_zip(path: &std::path::Path, entries: &[(&str, &[u8])]) {
    use std::io::Write;
    let file = std::fs::File::create(path).expect("建归档");
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (name, body) in entries {
        zip.start_file(*name, options).expect("写条目");
        zip.write_all(body).expect("写内容");
    }
    zip.finish().expect("收尾");
}

fn extract_body(path: &std::path::Path) -> (String, serde_json::Value) {
    (
        format!("/api/v1/fs/extract?path={}", encode(path)),
        serde_json::json!({ "path": uri_path(path) }),
    )
}

#[tokio::test]
async fn extract_unpacks_the_archive_beside_it() {
    let root = tempdir();
    let archive = root.path().join("资料.zip");
    write_zip(&archive, &[("a.txt", b"alpha"), ("sub/中文.txt", b"beta")]);
    let (uri, body) = extract_body(&archive);

    let resp = send_json(app_with(root.path(), true), "POST", &uri, body).await;
    let status = resp.status();
    let text = text_of(resp).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains("已解压"), "{text}");

    let target = root.path().join("资料");
    assert_eq!(std::fs::read(target.join("a.txt")).expect("读回"), b"alpha");
    assert_eq!(
        std::fs::read(target.join("sub/中文.txt")).expect("读回"),
        b"beta"
    );
    assert!(!has_leftovers(root.path()), "解压不该留下中转目录");
}

#[tokio::test]
async fn extract_needs_overwrite_and_respects_read_only() {
    let root = tempdir();
    let archive = root.path().join("data.zip");
    write_zip(&archive, &[("fresh.txt", b"new")]);
    std::fs::create_dir_all(root.path().join("data")).expect("建旧目录");
    std::fs::write(root.path().join("data/stale.txt"), b"old").expect("写旧文件");
    let (uri, body) = extract_body(&archive);

    let resp = send_json(app_with(root.path(), true), "POST", &uri, body.clone()).await;
    let status = resp.status();
    let text = text_of(resp).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("目标已存在"), "{text}");

    let readonly = send_json(app_with(root.path(), false), "POST", &uri, body.clone()).await;
    assert_eq!(readonly.status(), StatusCode::FORBIDDEN, "只读模式应拒绝");

    let mut overwrite = body;
    overwrite["overwrite"] = serde_json::Value::Bool(true);
    let resp = send_json(app_with(root.path(), true), "POST", &uri, overwrite).await;
    let status = resp.status();
    let text = text_of(resp).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(root.path().join("data/fresh.txt").is_file());
    assert!(
        !root.path().join("data/stale.txt").exists(),
        "覆盖是整目录替换"
    );
}

#[tokio::test]
async fn extract_refuses_unknown_formats_and_outside_paths() {
    let root = tempdir();
    let unsupported = root.path().join("a.7z");
    std::fs::write(&unsupported, b"7z").expect("写文件");
    let (uri, body) = extract_body(&unsupported);
    let resp = send_json(app_with(root.path(), true), "POST", &uri, body).await;
    let status = resp.status();
    let text = text_of(resp).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("不支持"), "{text}");

    let outside = tempdir();
    let escape = outside.path().join("x.zip");
    std::fs::write(&escape, b"PK").expect("写越界文件");
    let (uri, body) = extract_body(&escape);
    let resp = send_json(app_with(root.path(), true), "POST", &uri, body).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "越界路径应拒绝");
}

#[tokio::test]
async fn extract_can_keep_the_archive_layout() {
    let root = tempdir();
    let archive = root.path().join("pkg.zip");
    write_zip(
        &archive,
        &[("pkg/a.txt", b"alpha"), ("pkg/sub/b.txt", b"beta")],
    );
    let target = root.path().join("落点");
    let uri = format!("/api/v1/fs/extract?path={}", encode(&archive));
    let body = serde_json::json!({
        "path": uri_path(&archive),
        "dest": uri_path(&target),
        "collapse": false,
    });

    let resp = send_json(app_with(root.path(), true), "POST", &uri, body).await;
    let status = resp.status();
    let text = text_of(resp).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(
        target.join("pkg/a.txt").is_file(),
        "关闭展开后保留归档里的顶层目录"
    );
    assert!(target.join("pkg/sub/b.txt").is_file());
}
