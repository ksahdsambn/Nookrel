//! T107 integration tests:
//! - Test-embedded local read-only Mock Tower HTTP server (127.0.0.1 ephemeral port, strictly rejects writes)
//! - Scope preview before connecting, write-scope rejection, credential redaction
//! - 8-category readability inventory (projects, tasks, lists, docs, members, comments, attachments, tables)
//!   honestly reporting restricted/inaccessible categories without claiming full migration
//! - Zero writes to source Mock Tower and zero writes to Nookrel business tables during inventory
//! - Connection revocation immediately blocks subsequent reads (403 CONNECTION_REVOKED)
//! - Local export file import channel remains 100% functional after connection revocation

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::{any, get};
use axum::{Json, Router};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let mut p = std::env::temp_dir();
        let mut buf = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut buf);
        let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
        p.push(format!("nookrel-{tag}-{hex}"));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn make_app() -> (Router, TempDirGuard) {
    let tmp = TempDirGuard::new("t107");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t107"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    (
        build_router_with_state(WebState {
            services: Some(services),
            ..WebState::default()
        }),
        tmp,
    )
}

async fn json_req(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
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
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, val, cookies)
}

async fn spawn_mock_tower() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let read_hits = Arc::new(AtomicUsize::new(0));
    let write_attempts = Arc::new(AtomicUsize::new(0));
    let r_clone = read_hits.clone();
    let w_clone = write_attempts.clone();

    let mock_bundle = json!({
        "projects": [
            { "source_id": "tw-prj-1", "name": "隔离样本项目A", "description": "合成样本", "author_source_id": "tw-u1", "created_at_ms": 1700000000000i64 }
        ],
        "lists": [
            { "source_id": "tw-list-1", "project_source_id": "tw-prj-1", "name": "待办清单", "sort_order": 0 }
        ],
        "tasks": [
            { "source_id": "tw-task-1", "project_source_id": "tw-prj-1", "list_source_id": "tw-list-1", "title": "样本任务1", "description": "内容", "status": "todo", "author_source_id": "tw-u1", "created_at_ms": 1700000001000i64 }
        ],
        "docs": [
            { "source_id": "tw-doc-1", "project_source_id": "tw-prj-1", "title": "样本规范文档", "content": "正文", "author_source_id": "tw-u1", "created_at_ms": 1700000002000i64 }
        ],
        "members": [
            { "source_id": "tw-u1", "display_name": "张三", "email": "zhangsan@mock.local", "password_hash": "SHOULD_NEVER_BE_STORED" }
        ],
        "comments": [
            { "source_id": "tw-cmt-1", "project_source_id": "tw-prj-1", "target_type": "task", "target_source_id": "tw-task-1", "body": "样本评论", "author_source_id": "tw-u1", "created_at_ms": 1700000003000i64 }
        ],
        "attachments": [
            { "source_id": "tw-att-1", "project_source_id": "tw-prj-1", "file_name": "spec.txt", "mime_type": "text/plain", "size_bytes": 12, "sha256_hex": "abc", "content_utf8": "hello sample", "accessible": true, "author_source_id": "tw-u1", "created_at_ms": 1700000004000i64 },
            { "source_id": "tw-att-2", "project_source_id": "tw-prj-1", "file_name": "private.pdf", "mime_type": "application/pdf", "size_bytes": 100, "sha256_hex": "", "accessible": false, "inaccessible_reason": "403 restricted at source", "author_source_id": "tw-u1", "created_at_ms": 1700000005000i64 }
        ],
        "tables": [],
        "category_restrictions": {
            "tables": { "restricted_count": 2, "readable": false, "reason": "Tower open API does not expose custom tables; use local file supplement" }
        }
    });

    let router = Router::new()
        .route(
            "/api/v1/export-bundle",
            get(move |headers: axum::http::HeaderMap| {
                let r = r_clone.clone();
                let payload = mock_bundle.clone();
                async move {
                    let auth = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != "Bearer mock-ro-token-107" {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({ "error": "unauthorized" })),
                        );
                    }
                    r.fetch_add(1, Ordering::SeqCst);
                    (StatusCode::OK, Json(payload))
                }
            }),
        )
        .fallback(any(move |method: Method| {
            let w = w_clone.clone();
            async move {
                if method != Method::GET && method != Method::HEAD {
                    w.fetch_add(1, Ordering::SeqCst);
                }
                StatusCode::METHOD_NOT_ALLOWED
            }
        }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{}", addr), read_hits, write_attempts)
}

#[tokio::test]
async fn t107_tower_readonly_connection_revocation_inventory_and_local_channel() {
    let (app, _tmp) = make_app().await;
    let (mock_url, read_hits, write_attempts) = spawn_mock_tower().await;

    // 1. Setup owner & regular member
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t107",
            "team_name": "T107 Team",
            "admin_username": "admin107",
            "admin_password": "AdminPassword#107!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, la, ac) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin107", "password": "AdminPassword#107!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = ac.join("; ");
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    // Create non-admin user to verify 403
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "username": "user107",
            "display_name": "User 107",
            "password": "UserPassword#107!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, uc) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "user107", "password": "UserPassword#107!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let user_cookie = uc.join("; ");

    let (st, _, _) = json_req(
        &app,
        "GET",
        "/api/v1/migrations/tower/scope-preview",
        Some(&user_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 2. Scope preview before connecting
    let (st, preview, _) = json_req(
        &app,
        "GET",
        "/api/v1/migrations/tower/scope-preview",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(preview["read_only"], true);
    assert_eq!(preview["zero_source_write_guarantee"], true);
    assert_eq!(preview["declared_scopes"].as_array().unwrap().len(), 8);

    // Reject write scope on connection creation
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/connections",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "Bad Write Conn",
            "base_url": mock_url,
            "access_token": "mock-ro-token-107",
            "requested_scopes": ["projects:write"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. Register read-only connection & verify token is never echoed
    let (st, conn_res, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/connections",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "Local Mock Tower",
            "base_url": mock_url,
            "access_token": "mock-ro-token-107"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create conn: {conn_res}");
    assert!(!conn_res.to_string().contains("mock-ro-token-107"));
    let conn_uid = conn_res["connection"]["connection_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // 4. Run 8-category read-only inventory from Mock Tower
    let (st, inv_res, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/inventory/from-connection",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "connection_uid": conn_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "inventory: {inv_res}");
    let inv = &inv_res["inventory"];
    assert_eq!(inv["channel"], "tower_api");
    assert_eq!(
        inv["complete_migration_possible"], false,
        "must not falsely claim complete migration when tables/attachments are restricted"
    );
    let cats = inv["categories"].as_array().unwrap();
    assert_eq!(cats.len(), 8, "all 8 resource categories must be reported");
    let tbl_cat = cats.iter().find(|c| c["category"] == "tables").unwrap();
    assert_eq!(tbl_cat["readable"], false);
    assert_eq!(tbl_cat["requires_local_supplement"], true);
    let att_cat = cats
        .iter()
        .find(|c| c["category"] == "attachments")
        .unwrap();
    assert_eq!(att_cat["count"], 2);
    assert_eq!(att_cat["restricted_count"], 1);

    // Verify source Mock Tower saw 1 read and ZERO writes!
    assert_eq!(read_hits.load(Ordering::SeqCst), 1);
    assert_eq!(write_attempts.load(Ordering::SeqCst), 0);

    // Verify Nookrel business projects table still has 0 projects (inventory is read-only!)
    let (st, projs, _) = json_req(
        &app,
        "GET",
        "/api/v1/projects",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(projs["projects"].as_array().unwrap().len(), 0);

    // 5. Revoke connection -> subsequent read MUST fail with 403 CONNECTION_REVOKED
    let (st, rev_res, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/connections/{conn_uid}/revoke"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "revoke: {rev_res}");
    assert_eq!(rev_res["connection"]["status"], "revoked");

    let (st, blocked, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/inventory/from-connection",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "connection_uid": conn_uid })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "revoked conn must be blocked: {blocked}"
    );
    assert_eq!(blocked["code"], "CONNECTION_REVOKED");
    assert_eq!(
        read_hits.load(Ordering::SeqCst),
        1,
        "revoked conn must not hit source"
    );

    // 6. Local export file channel remains 100% functional after connection revocation
    let (st, local_inv, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/inventory/from-file",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "bundle": {
                "projects": [{ "source_id": "local-p1", "name": "本地导出项目" }],
                "tasks": [{ "source_id": "local-t1", "project_source_id": "local-p1", "title": "本地任务" }],
                "lists": [],
                "docs": [],
                "members": [{ "source_id": "local-u1", "display_name": "李四", "password_hash": "STRIP_ME" }],
                "comments": [],
                "attachments": [],
                "tables": [{ "source_id": "local-tbl-1", "project_source_id": "local-p1", "name": "补录表格", "columns": ["名称"], "rows": [] }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "local file inventory: {local_inv}");
    assert_eq!(local_inv["inventory"]["channel"], "local_file");
    assert_eq!(local_inv["inventory"]["complete_migration_possible"], true);
    assert_eq!(
        local_inv["inventory"]["categories"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
}
