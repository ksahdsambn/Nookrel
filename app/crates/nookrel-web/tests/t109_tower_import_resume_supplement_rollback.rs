//! T109 integration tests:
//! - Manual confirmation guard (confirmed_dry_run_hash required before write)
//! - Checkpoint interruption + resume without creating duplicates
//! - Repeated import deduplication by (source_type, source_id)
//! - Original author & timestamp preservation + strict password exclusion
//! - Local file supplement for missing categories (tables) and restricted attachments
//! - Bilingual reports (zh-CN / en) with per-category counts & SHA-256 attachment checksums
//! - Batch rollback reverting untouched items while preserving post-import manual edits

use axum::Json;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::{any, get};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::tower_migration::sha256_hex;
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

async fn make_app() -> (Router, Arc<DbPool>, TempDirGuard) {
    let tmp = TempDirGuard::new("t109");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool.clone(),
            &tmp.0,
            Some("init-tok-t109"),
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
        pool,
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
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val, cookies)
}

async fn spawn_mock_tower(att1_content: &str, att1_sha: &str) -> (String, Arc<AtomicUsize>) {
    let write_attempts = Arc::new(AtomicUsize::new(0));
    let w_clone = write_attempts.clone();
    let payload = json!({
        "projects": [
            { "source_id": "tw-prj-109", "name": "Tower Ops 109", "description": "ops", "author_source_id": "tw-u-1", "created_at_ms": 1700000000000_i64 }
        ],
        "lists": [
            { "source_id": "tw-lst-109", "project_source_id": "tw-prj-109", "name": "Sprint 1", "sort_order": 1 }
        ],
        "tasks": [
            { "source_id": "tw-tsk-1", "project_source_id": "tw-prj-109", "list_source_id": "tw-lst-109", "title": "Editable Task", "description": "desc1", "status": "open", "author_source_id": "tw-u-1", "assignee_source_id": "tw-u-1", "created_at_ms": 1700000002000_i64 },
            { "source_id": "tw-tsk-2", "project_source_id": "tw-prj-109", "list_source_id": "tw-lst-109", "title": "Untouched Task", "description": "desc2", "status": "done", "author_source_id": "tw-u-2", "created_at_ms": 1700000003000_i64 }
        ],
        "docs": [
            { "source_id": "tw-doc-1", "project_source_id": "tw-prj-109", "title": "Architecture Spec", "content": "Details", "author_source_id": "tw-u-1", "created_at_ms": 1700000004000_i64 }
        ],
        "members": [
            { "source_id": "tw-u-1", "display_name": "王明", "email": "wm@mock.local", "password_hash": "TOP_SECRET_HASH_DO_NOT_IMPORT" },
            { "source_id": "tw-u-2", "display_name": "李华", "email": "lh@mock.local", "password_hash": "ANOTHER_SECRET_HASH" }
        ],
        "comments": [
            { "source_id": "tw-cmt-1", "project_source_id": "tw-prj-109", "target_type": "task", "target_source_id": "tw-tsk-1", "body": "Origin comment", "author_source_id": "tw-u-1", "created_at_ms": 1700000005000_i64 }
        ],
        "attachments": [
            {
                "source_id": "tw-att-1",
                "project_source_id": "tw-prj-109",
                "file_name": "plan.txt",
                "mime_type": "text/plain",
                "size_bytes": att1_content.len(),
                "sha256_hex": att1_sha,
                "content_utf8": att1_content,
                "accessible": true,
                "author_source_id": "tw-u-1",
                "created_at_ms": 1700000006000_i64
            },
            {
                "source_id": "tw-att-2",
                "project_source_id": "tw-prj-109",
                "file_name": "restricted.csv",
                "mime_type": "text/csv",
                "size_bytes": 16,
                "accessible": false,
                "inaccessible_reason": "403 restricted in Tower API"
            }
        ],
        "tables": [],
        "category_restrictions": {
            "tables": { "readable": false, "restricted_count": 1, "reason": "Tower API does not expose tables" }
        }
    });

    let router = Router::new()
        .route(
            "/api/v1/export-bundle",
            get(move || {
                let p = payload.clone();
                async move { (StatusCode::OK, Json(p)) }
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
    (format!("http://{addr}"), write_attempts)
}

#[tokio::test]
async fn t109_commit_dedup_resume_author_time_no_password_supplement_and_rollback() {
    let (app, pool, _tmp) = make_app().await;
    let att1_content = "tower-attachment-body-109";
    let att1_sha = sha256_hex(att1_content.as_bytes());
    let (mock_url, write_attempts) = spawn_mock_tower(att1_content, &att1_sha).await;

    // 1. Setup & login admin
    let (st, val_s, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t109",
            "team_name": "T109 Team",
            "admin_username": "admin109",
            "admin_password": "StrongPassword!109"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {val_s}");

    let (st, val_l, cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin109", "password": "StrongPassword!109" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login: {val_l}");
    let cookie = cookies.join("; ");
    let csrf = val_l["csrf_token"].as_str().unwrap().to_owned();
    let admin_uid = val_l["user"]["user_uid"]
        .as_str()
        .or_else(|| val_l["user_uid"].as_str())
        .unwrap()
        .to_owned();

    // 2. Connect to local read-only Mock Tower & run inventory + dry-run
    let (st, conn_val, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/connections",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "Local Mock Tower 109",
            "base_url": mock_url,
            "access_token": "mock-ro-109"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "conn: {conn_val}");
    let conn_uid = conn_val["connection"]["connection_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, inv_val, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/inventory/from-connection",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "connection_uid": conn_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "inventory: {inv_val}");
    let batch_uid = inv_val["inventory"]["batch_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, dr_val, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/dry-run"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "selected_project_source_ids": ["tw-prj-109"],
            "member_mappings": { "tw-u-1": admin_uid, "tw-u-2": "unmapped" },
            "conflict_strategy": "skip"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "dry-run: {dr_val}");
    let dry_run_hash = dr_val["dry_run"]["dry_run_hash"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. Reject commit with wrong dry_run_hash (manual confirmation required)
    let (st_bad, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/commit"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "confirmed_dry_run_hash": "wrong-hash" })),
    )
    .await;
    assert_eq!(st_bad, StatusCode::CONFLICT);

    // 4. Commit with deterministic mid-batch checkpoint interruption (fail_after_items = 3)
    let (st_part, part_val, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/commit"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "confirmed_dry_run_hash": dry_run_hash,
            "locale": "zh-CN",
            "fail_after_items": 3
        })),
    )
    .await;
    assert_eq!(st_part, StatusCode::OK, "partial commit: {part_val}");
    assert_eq!(part_val["report"]["status"], "partial");
    assert_eq!(part_val["report"]["checkpoint_index"], 3);

    // 5. Resume from checkpoint in English -> completes remaining items with ZERO duplicates
    let (st_res, res_val, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/resume"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "locale": "en" })),
    )
    .await;
    assert_eq!(st_res, StatusCode::OK, "resume: {res_val}");
    let rep = &res_val["report"];
    assert_eq!(rep["status"], "completed");
    assert_eq!(rep["locale"], "en");
    assert_eq!(rep["passwords_imported"], 0);
    assert_eq!(
        rep["complete_migration_possible"], false,
        "tables + restricted att still missing"
    );
    assert_eq!(rep["file_checksums"].as_array().unwrap().len(), 1);
    assert_eq!(rep["file_checksums"][0]["sha256_hex"], att1_sha);

    // 6. Re-run resume/commit (repeated import) -> ZERO duplicates created!
    let (st_dup, dup_val, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/commit"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "confirmed_dry_run_hash": dry_run_hash, "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(st_dup, StatusCode::OK, "repeat commit: {dup_val}");
    let dup_cats = dup_val["report"]["categories"].as_array().unwrap();
    for c in dup_cats {
        assert_eq!(
            c["imported_count"], 0,
            "repeat import must create 0 new items: {c}"
        );
    }

    // 7. Verify DB counts, author & timestamp preservation, and zero password import
    let (p_cnt, l_cnt, t_cnt, d_cnt, c_cnt, f_cnt, u_cnt, t1_author, t1_ts, t2_author, batch_raw) =
        pool.read(|conn| {
            let p: i64 = conn.query_row(
                "SELECT COUNT(1) FROM projects WHERE status = 'active'",
                [],
                |r| r.get(0),
            )?;
            let l: i64 = conn.query_row(
                "SELECT COUNT(1) FROM task_lists WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let t: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tasks WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let d: i64 = conn.query_row(
                "SELECT COUNT(1) FROM doc_documents WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let c: i64 = conn.query_row(
                "SELECT COUNT(1) FROM comments WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let f: i64 = conn.query_row(
                "SELECT COUNT(1) FROM files WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let u: i64 = conn.query_row("SELECT COUNT(1) FROM users", [], |r| r.get(0))?;
            let (t1a, t1ts): (String, i64) = conn.query_row(
                "SELECT created_by_uid, created_at_ms FROM tasks WHERE title = 'Editable Task'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let t2a: String = conn.query_row(
                "SELECT created_by_uid FROM tasks WHERE title = 'Untouched Task'",
                [],
                |r| r.get(0),
            )?;
            let br: String = conn.query_row(
                "SELECT source_bundle_json FROM tower_migration_batches LIMIT 1",
                [],
                |r| r.get(0),
            )?;
            Ok((p, l, t, d, c, f, u, t1a, t1ts, t2a, br))
        })
        .await
        .unwrap();

    assert_eq!(
        (p_cnt, l_cnt, t_cnt, d_cnt, c_cnt, f_cnt, u_cnt),
        (1, 1, 2, 1, 1, 1, 1)
    );
    assert_eq!(t1_author, admin_uid, "mapped author preserved");
    assert_eq!(t1_ts, 1700000002000, "original Tower timestamp preserved");
    assert_eq!(
        t2_author, "tower:tw-u-2",
        "unmapped original author preserved"
    );
    assert!(
        !batch_raw.contains("TOP_SECRET_HASH_DO_NOT_IMPORT")
            && !batch_raw.contains("ANOTHER_SECRET_HASH"),
        "passwords must NEVER be stored anywhere"
    );

    // 8. Local file supplement for missing tables + previously restricted attachment
    let att2_content = "col1,col2\n1,2\n";
    let att2_sha = sha256_hex(att2_content.as_bytes());
    let (st_sup, sup_val, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/supplement"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "locale": "zh-CN",
            "bundle": {
                "tables": [
                    {
                        "source_id": "tw-tbl-1",
                        "project_source_id": "tw-prj-109",
                        "name": "Asset Register",
                        "columns": ["Asset", "Owner"],
                        "rows": [
                            { "Asset": "Server-A", "Owner": "Ops" },
                            { "Asset": "Server-B", "Owner": "Ops" }
                        ],
                        "author_source_id": "tw-u-1",
                        "created_at_ms": 1700000007000_i64
                    }
                ],
                "attachments": [
                    {
                        "source_id": "tw-att-2",
                        "project_source_id": "tw-prj-109",
                        "file_name": "restricted.csv",
                        "mime_type": "text/csv",
                        "size_bytes": att2_content.len(),
                        "sha256_hex": att2_sha,
                        "content_utf8": att2_content,
                        "accessible": true,
                        "author_source_id": "tw-u-1",
                        "created_at_ms": 1700000008000_i64
                    }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st_sup, StatusCode::OK, "supplement: {sup_val}");
    assert_eq!(sup_val["report"]["complete_migration_possible"], true);
    assert_eq!(
        sup_val["report"]["file_checksums"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 9. Simulate post-import manual edit on "Editable Task"
    pool.write(|conn| {
        conn.execute(
            "UPDATE tasks SET title = 'Manually Edited Task', version = version + 1, updated_at_ms = 1800000000000
             WHERE title = 'Editable Task'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // 10. Rollback batch -> untouched items reverted, manually edited task + parent list + project PRESERVED!
    let (st_rb, rb_val, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/rollback"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(st_rb, StatusCode::OK, "rollback: {rb_val}");
    let rb = &rb_val["rollback"];
    assert_eq!(rb["status"], "rolled_back");
    assert!(
        rb["rolled_back_count"].as_u64().unwrap() >= 5,
        "untouched items rolled back: {rb}"
    );
    let preserved = rb["preserved_manual_edits"].as_array().unwrap();
    assert!(
        preserved.iter().any(|p| p["source_id"] == "tw-tsk-1"),
        "manually edited task must be preserved: {preserved:?}"
    );
    assert!(
        preserved.iter().any(|p| p["source_id"] == "tw-prj-109"),
        "parent project of manually edited task must be preserved: {preserved:?}"
    );

    // Verify DB state after rollback
    let (active_tasks, preserved_title, active_docs, active_tables, active_files, active_projs) =
        pool.read(|conn| {
            let at: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tasks WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let pt: String = conn.query_row(
                "SELECT title FROM tasks WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let ad: i64 = conn.query_row(
                "SELECT COUNT(1) FROM doc_documents WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let atb: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tbl_tables WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let af: i64 = conn.query_row(
                "SELECT COUNT(1) FROM files WHERE deleted_at_ms IS NULL",
                [],
                |r| r.get(0),
            )?;
            let ap: i64 = conn.query_row(
                "SELECT COUNT(1) FROM projects WHERE status = 'active'",
                [],
                |r| r.get(0),
            )?;
            Ok((at, pt, ad, atb, af, ap))
        })
        .await
        .unwrap();

    assert_eq!(active_tasks, 1, "only manually edited task remains active");
    assert_eq!(preserved_title, "Manually Edited Task");
    assert_eq!(active_docs, 0, "untouched doc rolled back");
    assert_eq!(active_tables, 0, "untouched supplemented table rolled back");
    assert_eq!(active_files, 0, "untouched attachments rolled back");
    assert_eq!(
        active_projs, 1,
        "parent project preserved for manually edited task"
    );
    assert_eq!(
        write_attempts.load(Ordering::SeqCst),
        0,
        "zero writes to source Mock Tower"
    );
}
