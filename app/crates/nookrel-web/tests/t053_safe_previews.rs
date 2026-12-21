//! Integration tests for T053: Safe previews & thumbnails for Chinese TXT/Markdown/JSON,
//! EXIF-rotated JPEG (orientation 6 -> 90 deg), multi-page PDF with Chinese text page +
//! scanned no-text page (NEVER fabricating text!), ZIP archive listing, and source anchors.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::{Cursor, Write};
use std::sync::Arc;
use time::OffsetDateTime;
use tower::ServiceExt;

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = if let Some(val) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (st, val, cookies)
}

async fn upload_bytes(
    app: &axum::Router,
    puid: &str,
    cookie: &str,
    csrf: &str,
    name: &str,
    mime: &str,
    bytes: &[u8],
) -> String {
    let (st, s, _) = send_json(
        app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": name,
            "declared_mime": mime,
            "total_size_bytes": bytes.len() as i64,
            "chunk_size_bytes": bytes.len().max(1) as i64
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let suid = s["session_uid"].as_str().unwrap();

    let req = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"))
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .body(Body::from(bytes.to_vec()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(req).await.unwrap().status(),
        StatusCode::OK
    );

    let (st, done, _) = send_json(
        app,
        Method::POST,
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    done["file_uid"].as_str().unwrap().to_owned()
}

fn build_exif_rotated_jpeg(orientation: u16) -> Vec<u8> {
    // Minimal valid JPEG with APP1 Exif (little-endian TIFF) Orientation tag 0x0112 + EOI
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II"); // little-endian
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset = 8
    tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
    tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation tag
    tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_le_bytes()); // count = 1
    tiff.extend_from_slice(&orientation.to_le_bytes());
    tiff.extend_from_slice(&0u16.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

    let mut app1_payload = Vec::new();
    app1_payload.extend_from_slice(b"Exif\0\0");
    app1_payload.extend_from_slice(&tiff);
    let seg_len = (app1_payload.len() + 2) as u16;

    let mut jpg = Vec::new();
    jpg.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
    jpg.extend_from_slice(&seg_len.to_be_bytes());
    jpg.extend_from_slice(&app1_payload);
    jpg.extend_from_slice(&[0xFF, 0xD9]);
    jpg
}

fn ck(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .find_map(|c| c.split(';').next().map(str::to_owned))
        .unwrap_or_default()
}

#[tokio::test]
async fn t053_chinese_md_json_rotated_jpeg_scanned_pdf_and_zip_previews() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t053-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t053.db"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(pool.clone(), &dir, Some("init-t053"), false, None, None)
            .await
            .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services),
        ..WebState::default()
    });

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-t053",
            "team_name": "T053 Team",
            "admin_username": "admin53",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (_, la, cka) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin53", "password": "AdminPassword123!" })),
    )
    .await;
    let admin_ck = ck(&cka);
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (_, proj, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/projects",
        Some(&admin_ck),
        Some(&admin_csrf),
        Some(json!({ "name": "Preview Proj" })),
    )
    .await;
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. Multi-page Chinese Markdown (60 lines -> 2 pages)
    let md_lines: Vec<String> = (1..=60).map(|i| format!("第{i}行：中文需求说明")).collect();
    let md_fuid = upload_bytes(
        &app,
        &puid,
        &admin_ck,
        &admin_csrf,
        "zh-spec.md",
        "text/markdown",
        md_lines.join("\n").as_bytes(),
    )
    .await;
    let (st, p1, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{md_fuid}/preview?page=1"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p1["preview_kind"], "markdown");
    assert_eq!(p1["total_pages"], 2);
    assert_eq!(p1["source_anchor"], "line:1");
    assert!(p1["text"].as_str().unwrap().contains("第1行：中文需求说明"));

    let (st, p2, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{md_fuid}/preview?page=2"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p2["source_anchor"], "line:51");
    assert!(
        p2["text"]
            .as_str()
            .unwrap()
            .contains("第60行：中文需求说明")
    );

    // 2. JSON preview (pretty-printed & sanitized)
    let json_fuid = upload_bytes(
        &app,
        &puid,
        &admin_ck,
        &admin_csrf,
        "cfg.json",
        "application/json",
        r#"{"title":"中文配置","ok":true}"#.as_bytes(),
    )
    .await;
    let (st, jp, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{json_fuid}/preview"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(jp["preview_kind"], "json");
    assert!(jp["text"].as_str().unwrap().contains("中文配置"));

    // 3. EXIF-rotated JPEG (Orientation=6 -> 90 deg) + thumbnail endpoint
    let jpg = build_exif_rotated_jpeg(6);
    let jpg_fuid = upload_bytes(
        &app,
        &puid,
        &admin_ck,
        &admin_csrf,
        "rotated.jpg",
        "image/jpeg",
        &jpg,
    )
    .await;
    let (st, ip, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{jpg_fuid}/preview"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ip["preview_kind"], "image");
    assert_eq!(ip["exif_orientation"], 6);
    assert_eq!(ip["rotation_degrees"], 90);
    let thumb_url = ip["thumbnail_path"].as_str().unwrap();
    let tresp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(thumb_url)
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::COOKIE, &admin_ck)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tresp.status(), StatusCode::OK);
    assert_eq!(tresp.headers().get("x-rotation-degrees").unwrap(), "90");

    // 4. Multi-page PDF: Page 1 has Chinese text, Page 2 is scanned image-only (ZERO fabricated text!)
    let pdf = b"%PDF-1.4\n1 0 obj << /Type /Page >> stream\nBT (\xe4\xb8\xad\xe6\x96\x87PDF\xe7\xac\xac\xe4\xb8\x80\xe9\xa1\xb5) Tj ET\nendstream endobj\n2 0 obj << /Type /Page >> stream\n/Im1 Do\nendstream endobj\n%%EOF";
    let pdf_fuid = upload_bytes(
        &app,
        &puid,
        &admin_ck,
        &admin_csrf,
        "doc.pdf",
        "application/pdf",
        pdf,
    )
    .await;
    let (st, pdf1, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{pdf_fuid}/preview?page=1"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pdf1["total_pages"], 2);
    assert_eq!(pdf1["scanned_no_text"], false);
    assert_eq!(pdf1["source_anchor"], "page:1");
    assert!(pdf1["text"].as_str().unwrap().contains("中文PDF第一页"));

    let (st, pdf2, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{pdf_fuid}/preview?page=2"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pdf2["scanned_no_text"], true);
    assert!(pdf2["text"].is_null()); // NEVER fabricate text for scanned pages!
    assert_eq!(pdf2["source_anchor"], "page:2");

    // 5. ZIP archive listing without fabricating body text
    let mut zbuf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zbuf);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("docs/说明.txt", opts).unwrap();
        zw.write_all(b"archive entry payload").unwrap();
        zw.finish().unwrap();
    }
    let zip_fuid = upload_bytes(
        &app,
        &puid,
        &admin_ck,
        &admin_csrf,
        "bundle.zip",
        "application/zip",
        &zbuf.into_inner(),
    )
    .await;
    let (st, zp, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/projects/{puid}/files/{zip_fuid}/preview"),
        Some(&admin_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(zp["preview_kind"], "archive");
    assert!(zp["text"].is_null());
    assert_eq!(zp["archive_entries"][0]["name"], "docs/说明.txt");
    assert_eq!(
        zp["archive_entries"][0]["source_anchor"],
        "entry:docs/说明.txt"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
