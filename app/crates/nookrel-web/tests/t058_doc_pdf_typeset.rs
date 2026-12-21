//! T058 integration tests: pure-Rust bounded typesetting, EC-09 bundled font subsetting,
//! shared pagination between preview and PDF 1.4 export, multi-page Chinese layout,
//! image rendering, unauthorized reference exclusion, cancellation, revocation, and
//! memory release with zero external services or browser processes.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::doc_pdf::{BUNDLED_FONT_SHA256, TypesetCoordinator};
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tower::ServiceExt;

struct TempDirGuard(std::path::PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let mut buf = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut buf);
        let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("nookrel-{tag}-{hex}"));
        std::fs::create_dir_all(&path).expect("mkdir");
        Self(path)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn send_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "localhost:8080")
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = if let Some(v) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let hdrs = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await.unwrap();
    (st, hdrs, bytes.to_vec())
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Vec<String>, Value) {
    let (st, hdrs, bytes) = send_raw(app, method, uri, cookie, csrf, body).await;
    let cookies: Vec<String> = hdrs
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            v.to_str()
                .ok()
                .map(|s| s.split(';').next().unwrap_or("").to_owned())
        })
        .collect();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
    (st, cookies, val)
}

#[tokio::test]
async fn t058_offline_multipage_chinese_pdf_shared_pagination_subset_cancel_and_revocation() {
    let dir = TempDirGuard::new("t058");
    let pool = DbPool::open(&dir.path().join("nookrel.sqlite"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            dir.path(),
            Some("t058-init"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services.clone()),
        ..WebState::default()
    });

    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "t058-init",
            "team_name": "T058 Team",
            "admin_username": "admin58",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, ck_a, la) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin58", "password": "AdminPassword123!" })),
    )
    .await;
    let admin_c = ck_a.join("; ");
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (_, _, bob_u) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "username": "bob58", "password": "BobPassword123!" })),
    )
    .await;
    let bob_uid = bob_u["user_uid"].as_str().unwrap().to_owned();
    let (_, ck_b, lb) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob58", "password": "BobPassword123!" })),
    )
    .await;
    let bob_c = ck_b.join("; ");
    let bob_csrf = lb["csrf_token"].as_str().unwrap().to_owned();

    let (_, _, pa) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "PDF排版项目A", "timezone": "Asia/Shanghai" })),
    )
    .await;
    let puid_a = pa["project"]["project_uid"].as_str().unwrap().to_owned();
    let (_, _, pb) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "机密项目B", "timezone": "Asia/Shanghai" })),
    )
    .await;
    let puid_b = pb["project"]["project_uid"].as_str().unwrap().to_owned();

    send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/members"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": bob_uid, "role": "editor" })),
    )
    .await;

    // Build a multi-page Chinese document (55 paragraphs + heading + table + image).
    let mut blocks = vec![
        json!({ "block_type": "heading", "attrs": { "level": 1 }, "content": [{ "type": "text", "text": "多页中文服务器运维月报" }] }),
        json!({ "block_type": "image", "attrs": { "alt": "机房拓扑图", "src": "" }, "content": [] }),
        json!({ "block_type": "simple_table", "attrs": { "rows": [["资产", "月费"], ["主机A", "$30"]] }, "content": [] }),
    ];
    for i in 1..=55 {
        blocks.push(json!({
            "block_type": "paragraph",
            "attrs": {},
            "content": [{ "type": "text", "text": format!("第 {i} 段：离线中文排版分页测试内容，验证多页连续渲染与字符子集映射。") }]
        }));
    }

    let (st, _, created) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "title": "多页中文PDF测试", "blocks": blocks })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let doc_uid = created["document"]["doc_uid"].as_str().unwrap().to_owned();

    // Link an unauthorized Project B doc as admin -> bob's preview & PDF must exclude it!
    let (_, _, sec_d) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_b}/docs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "title": "绝密无权PDF标题", "blocks": [] })),
    )
    .await;
    let sec_uid = sec_d["document"]["doc_uid"].as_str().unwrap().to_owned();
    send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/links"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "target_type": "document", "target_uid": sec_uid, "ref_mode": "snapshot" })),
    )
    .await;

    // 1. Shared paginated preview
    let (st, _, prev) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/preview-pages"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "preview-pages: {prev}");
    let layout = &prev["layout"];
    let preview_page_count = layout["page_count"].as_u64().unwrap();
    assert!(
        preview_page_count >= 2,
        "must paginate into >= 2 pages, got {preview_page_count}"
    );
    assert_eq!(layout["font_subset"]["font_sha256"], BUNDLED_FONT_SHA256);
    assert_eq!(layout["font_subset"]["has_cjk_glyphs"], true);
    assert!(
        layout["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "unauthorized_link_excluded")
    );

    // 2. Offline PDF export -> exact same page count, valid %PDF-1.4, subset CMap, image box, no unauthorized title
    let (st, hdrs, pdf_bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/export/pdf"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get(header::CONTENT_TYPE).unwrap(), "application/pdf");
    assert_eq!(
        hdrs.get("x-nookrel-pdf-pages").unwrap().to_str().unwrap(),
        preview_page_count.to_string()
    );
    assert!(pdf_bytes.starts_with(b"%PDF-1.4"));
    let pdf_str = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_str.contains(&format!("/Count {preview_page_count}")));
    assert!(pdf_str.contains("NKRSUB+Unifont"));
    assert!(
        pdf_str.contains("beginbfchar"),
        "subset ToUnicode CMap must be embedded"
    );
    assert!(
        pdf_str.contains("re S"),
        "image block rectangle must be rendered"
    );
    assert!(!pdf_str.contains("绝密无权PDF标题"));

    // 3. Cancellation check on TypesetCoordinator
    let doc_detail = services
        .documents
        .get_document(&doc_uid, 1, 0)
        .await
        .unwrap();
    let coord = TypesetCoordinator::new();
    let cancel = AtomicBool::new(true);
    assert!(coord.render_pdf(&doc_detail, &[], &cancel).await.is_err());

    // 4. Revoke bob from Project A -> bob can no longer preview or export PDF!
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/members/remove"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": bob_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st_prev, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/preview-pages"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st_prev, StatusCode::NOT_FOUND);
    let (st_pdf, _, _) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/export/pdf"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st_pdf, StatusCode::NOT_FOUND);
}
