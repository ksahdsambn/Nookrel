//! T057 integration tests: Markdown & DOCX import preview, sanitization, complex layout
//! issue reporting, immutable original preservation, round-trip of Chinese headings, lists,
//! tables, images, and permission-checked export (excluding unauthorized links).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::doc_exchange::parse_docx;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::{Cursor, Write};
use std::sync::Arc;
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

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
) -> (StatusCode, Vec<String>, Vec<u8>) {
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
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            v.to_str()
                .ok()
                .map(|s| s.split(';').next().unwrap_or("").to_owned())
        })
        .collect();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    (st, cookies, bytes.to_vec())
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Vec<String>, Value) {
    let (st, cookies, bytes) = send_raw(app, method, uri, cookie, csrf, body).await;
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
    (st, cookies, val)
}

fn build_complex_docx() -> Vec<u8> {
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>季度费用汇总报告</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>清单项甲</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>清单项乙</w:t></w:r></w:p>
    <w:tbl>
      <w:tr><w:tc><w:p><w:r><w:t>供应商</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>月费</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>甲方云</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>$30</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:drawing/><w:t>费用趋势图</w:t></w:r></w:p>
    <w:p><w:r><w:t>R&amp;D &lt; 100 &gt; 50 &quot;ok&quot; &apos;yes&apos;</w:t></w:r></w:p>
    <w:p><w:r><w:txbxContent><w:p><w:r><w:t>浮动文本框</w:t></w:r></w:p></w:txbxContent></w:r></w:p>
  </w:body>
</w:document>"#;
    let mut cur = Cursor::new(Vec::new());
    {
        let mut z = ZipWriter::new(&mut cur);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        z.start_file("word/document.xml", opts).unwrap();
        z.write_all(doc_xml.as_bytes()).unwrap();
        z.start_file("word/header1.xml", opts).unwrap();
        z.write_all(b"<w:hdr/>").unwrap();
        z.start_file("word/vbaProject.bin", opts).unwrap();
        z.write_all(b"FAKE_MACRO_NEVER_RUN").unwrap();
        z.finish().unwrap();
    }
    cur.into_inner()
}

#[tokio::test]
async fn t057_markdown_and_docx_roundtrip_sanitization_originals_and_export_authz() {
    let dir = TempDirGuard::new("t057");
    let pool = DbPool::open(&dir.path().join("nookrel.sqlite"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            dir.path(),
            Some("t057-init"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let app = build_router_with_state(WebState {
        services: Some(services),
        ..WebState::default()
    });

    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "t057-init",
            "team_name": "T057 Team",
            "admin_username": "admin57",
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
        Some(json!({ "identifier": "admin57", "password": "AdminPassword123!" })),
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
        Some(json!({ "username": "bob57", "password": "BobPassword123!" })),
    )
    .await;
    let bob_uid = bob_u["user_uid"].as_str().unwrap().to_owned();
    let (_, ck_b, lb) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob57", "password": "BobPassword123!" })),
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
        Some(json!({ "name": "文档交换A", "timezone": "Asia/Shanghai" })),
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

    // 1. Markdown preview + sanitization + commit (preserves original) + export round-trip
    let md_src = "# 中文标题演示\n\n- 列表一\n- 列表二\n\n| 列A | 列B |\n| --- | --- |\n| 10 | 20 |\n\n![架构图](https://example.com/a.png)\n\n安全文本<script>alert(1)</script>结尾\n\n混写链接 JavaScript:alert(1) 与 <Iframe src=\"https://evil.example\">嵌入式</Iframe> 保留\n";
    let (st, _, prev) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs/import/preview"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "format": "markdown", "file_name": "guide.md", "content": md_src })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "md preview: {prev}");
    assert!(
        prev["preview"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "sanitized")
    );

    let (st, _, committed_md) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs/import/commit"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "format": "markdown", "file_name": "guide.md", "content": md_src })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "md commit: {committed_md}");
    assert!(
        !committed_md["original_file_uid"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert_eq!(committed_md["original_blake3"].as_str().unwrap().len(), 64);
    let md_doc_uid = committed_md["document"]["doc_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Link an unauthorized Project B doc to md_doc_uid as admin -> bob's export must exclude it!
    let (_, _, sec_d) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_b}/docs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "title": "绝密不可导出标题", "blocks": [] })),
    )
    .await;
    let sec_uid = sec_d["document"]["doc_uid"].as_str().unwrap().to_owned();
    send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{md_doc_uid}/links"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "target_type": "document", "target_uid": sec_uid, "ref_mode": "snapshot" })),
    )
    .await;

    let (st, _, exp_md) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{md_doc_uid}/export/markdown"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let exported_text = exp_md["export"]["markdown"].as_str().unwrap();
    assert!(exported_text.contains("# 中文标题演示"));
    assert!(exported_text.contains("- 列表一"));
    assert!(exported_text.contains("| 列A | 列B |"));
    assert!(exported_text.contains("![架构图]"));
    assert!(!exported_text.contains("<script>"));
    assert!(
        !exported_text.to_ascii_lowercase().contains("javascript:"),
        "mixed-case javascript: scheme leaked: {exported_text}"
    );
    assert!(
        !exported_text.to_ascii_lowercase().contains("<iframe"),
        "mixed-case <Iframe> tag leaked: {exported_text}"
    );
    assert!(
        !exported_text.to_ascii_lowercase().contains("</iframe>"),
        "mixed-case </Iframe> tag leaked: {exported_text}"
    );
    assert!(
        !exported_text.contains("绝密不可导出标题"),
        "unauthorized link leaked!"
    );
    assert!(
        exp_md["export"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "unauthorized_link_excluded")
    );

    // 2. Complex DOCX import preview -> reports header, floating textbox, macro -> commit -> export DOCX -> re-parse round-trip!
    let docx_bytes = build_complex_docx();
    let docx_b64 = base64::engine::general_purpose::STANDARD.encode(&docx_bytes);
    let (st, _, committed_docx) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs/import/commit"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "format": "docx", "file_name": "report.docx", "content": docx_b64 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "docx commit: {committed_docx}");
    let docx_issues = committed_docx["issues"].as_array().unwrap();
    assert!(
        docx_issues
            .iter()
            .any(|i| i["location"] == "word/header1.xml")
    );
    assert!(
        docx_issues
            .iter()
            .any(|i| i["location"] == "word/vbaProject.bin")
    );
    assert!(
        docx_issues
            .iter()
            .any(|i| i["detail"].as_str().unwrap().contains("txbxContent"))
    );
    let docx_doc_uid = committed_docx["document"]["doc_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, exported_docx_bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/docs/{docx_doc_uid}/export/docx"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let reparsed = parse_docx(&exported_docx_bytes, "roundtrip").expect("reparse exported docx");
    assert!(reparsed.blocks.iter().any(|b| b.block_type == "heading"));
    assert!(
        reparsed
            .blocks
            .iter()
            .any(|b| b.block_type == "bullet_list")
    );
    assert!(
        reparsed
            .blocks
            .iter()
            .any(|b| b.block_type == "simple_table")
    );
    assert!(reparsed.blocks.iter().any(|b| b.block_type == "image"));
    assert!(
        reparsed.blocks.iter().any(|b| {
            b.block_type == "paragraph"
                && b.content
                    .as_array()
                    .and_then(|arr| arr.first())
                    .and_then(|n| n.get("text"))
                    .and_then(Value::as_str)
                    == Some("R&D < 100 > 50 \"ok\" 'yes'")
        }),
        "DOCX entity round-trip lost characters: {:?}",
        reparsed.blocks
    );
}
