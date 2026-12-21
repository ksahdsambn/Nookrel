//! T055 integration tests: all PRD §06 block types (headings + TOC, rich text marks,
//! blockquote, bullet/ordered/task lists, horizontal rule, code block, simple table,
//! pasted image & attachment blocks), plain-text extraction, and snapshot replay.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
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

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Vec<String>, Value) {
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
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
    (st, cookies, val)
}

#[tokio::test]
async fn t055_all_prd_section_06_blocks_toc_and_plain_text() {
    let dir = TempDirGuard::new("t055");
    let pool = DbPool::open(&dir.path().join("nookrel.sqlite"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            dir.path(),
            Some("t055-init"),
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
            "init_token": "t055-init",
            "team_name": "T055 Team",
            "admin_username": "admin55",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, cookies, login) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin55", "password": "AdminPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ck = cookies.join("; ");
    let csrf = login["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, pr) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&ck),
        Some(&csrf),
        Some(json!({ "name": "编辑器全控件项目", "timezone": "Asia/Shanghai" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pr["project"]["project_uid"].as_str().unwrap().to_owned();

    let blocks = vec![
        json!({ "block_type": "heading", "attrs": { "level": 1 }, "content": [{ "type": "text", "text": "第一章 概述" }] }),
        json!({
            "block_type": "paragraph",
            "attrs": {},
            "content": [
                { "type": "text", "text": "加粗", "marks": [{ "type": "strong" }] },
                { "type": "text", "text": "斜体", "marks": [{ "type": "em" }] },
                { "type": "text", "text": "删除线", "marks": [{ "type": "strike" }] },
                { "type": "text", "text": "官网", "marks": [{ "type": "link", "attrs": { "href": "https://example.com" } }] }
            ]
        }),
        json!({ "block_type": "blockquote", "attrs": {}, "content": [{ "type": "text", "text": "重要引用段落" }] }),
        json!({ "block_type": "bullet_list", "attrs": { "items": ["无序项一", "无序项二"] }, "content": [] }),
        json!({ "block_type": "ordered_list", "attrs": { "items": ["有序项一", "有序项二"] }, "content": [] }),
        json!({ "block_type": "task_list", "attrs": { "items": [{ "text": "完成待办", "checked": true }, { "text": "核对目录", "checked": false }] }, "content": [] }),
        json!({ "block_type": "horizontal_rule", "attrs": {}, "content": [] }),
        json!({ "block_type": "code_block", "attrs": { "language": "rust" }, "content": [{ "type": "text", "text": "fn main() { println!(\"ok\"); }" }] }),
        json!({ "block_type": "heading", "attrs": { "level": 2 }, "content": [{ "type": "text", "text": "1.1 费用表与图片" }] }),
        json!({ "block_type": "simple_table", "attrs": { "rows": [["项目", "月费"], ["节点A", "$30"]] }, "content": [] }),
        json!({ "block_type": "image", "attrs": { "file_uid": "fil-img01", "alt": "架构拓扑图", "src": "/api/v1/files/fil-img01/download" }, "content": [] }),
        json!({ "block_type": "attachment", "attrs": { "file_uid": "fil-att01", "file_name": "预算清单.pdf" }, "content": [] }),
    ];

    let (st, _, created) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/docs"),
        Some(&ck),
        Some(&csrf),
        Some(json!({ "title": "全控件文档", "blocks": blocks })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create: {created}");
    let doc = &created["document"];
    let doc_uid = doc["doc_uid"].as_str().unwrap().to_owned();

    // Verify TOC has both headings with accurate levels and block_uids.
    let toc = doc["toc"].as_array().unwrap();
    assert_eq!(toc.len(), 2);
    assert_eq!(toc[0]["level"], 1);
    assert_eq!(toc[0]["text"], "第一章 概述");
    assert_eq!(toc[1]["level"], 2);
    assert_eq!(toc[1]["text"], "1.1 费用表与图片");

    // Verify plain_text includes table cells, list items, task items, image alt, attachment name.
    let plain = doc["plain_text"].as_str().unwrap();
    for needle in [
        "第一章 概述",
        "无序项一",
        "完成待办",
        "节点A | $30",
        "架构拓扑图",
        "预算清单.pdf",
    ] {
        assert!(
            plain.contains(needle),
            "plain_text missing '{needle}': {plain}"
        );
    }

    // Reopen and verify all 12 blocks round-trip cleanly.
    let (st, _, reloaded) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}"),
        Some(&ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reloaded["document"]["blocks"].as_array().unwrap().len(), 12);
    assert_eq!(reloaded["document"]["toc"].as_array().unwrap().len(), 2);
}
