//! T108 integration tests:
//! - Migration dry-run with duplicate display-name member disambiguation
//! - Restricted/unexposed categories & inaccessible/corrupted attachments in missing_manifest
//!   (never counted in will_write_count or falsely reported as migrated)
//! - Conflict strategy preview (skip / rename / overwrite_by_source)
//! - Deterministic dry_run_hash
//! - Strict zero-write guarantee to all Nookrel business tables during dry-run

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::tower_migration::sha256_hex;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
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
    let tmp = TempDirGuard::new("t108");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool.clone(),
            &tmp.0,
            Some("init-tok-t108"),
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

async fn bootstrap_admin(app: &Router) -> (String, String, String) {
    let (st, val, _) = json_req(
        app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t108",
            "team_name": "T108 Team",
            "admin_username": "t108admin",
            "admin_password": "StrongPassword!108"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {val}");

    let (st_l, val_l, cookies) = json_req(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "t108admin",
            "password": "StrongPassword!108"
        })),
    )
    .await;
    assert_eq!(st_l, StatusCode::OK, "login: {val_l}");
    let cookie = cookies.join("; ");
    let csrf = val_l["csrf_token"].as_str().unwrap().to_owned();
    let uid = val_l["user"]["user_uid"]
        .as_str()
        .or_else(|| val_l["user_uid"].as_str())
        .or_else(|| val["user"]["user_uid"].as_str())
        .or_else(|| val["admin"]["user_uid"].as_str())
        .unwrap()
        .to_owned();
    (cookie, csrf, uid)
}

fn sha256_str(s: &str) -> String {
    sha256_hex(s.as_bytes())
}

async fn business_table_counts(pool: &DbPool) -> (i64, i64, i64, i64, i64) {
    pool.read(|conn| {
        let p: i64 = conn.query_row("SELECT COUNT(1) FROM projects", [], |r| r.get(0))?;
        let t: i64 = conn.query_row("SELECT COUNT(1) FROM tasks", [], |r| r.get(0))?;
        let d: i64 = conn.query_row("SELECT COUNT(1) FROM doc_documents", [], |r| r.get(0))?;
        let tb: i64 = conn.query_row("SELECT COUNT(1) FROM tbl_tables", [], |r| r.get(0))?;
        let f: i64 = conn.query_row("SELECT COUNT(1) FROM files", [], |r| r.get(0))?;
        Ok((p, t, d, tb, f))
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn t108_dry_run_duplicate_members_missing_manifest_conflicts_and_zero_writes() {
    let (app, pool, _tmp) = make_app().await;
    let (cookie, csrf, admin_uid) = bootstrap_admin(&app).await;

    // Create one pre-existing project with the same name as a Tower source project to trigger conflict preview
    let (st_p, val_p, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Core Ops", "visibility": "team" })),
    )
    .await;
    assert_eq!(
        st_p,
        StatusCode::CREATED,
        "create existing project: {val_p}"
    );

    let counts_before = business_table_counts(&pool).await;
    assert_eq!(counts_before.0, 1);

    // Build an isolated Tower sample with:
    // - Duplicate display name members ("林晓" x 2)
    // - Restricted category ("tables" not readable, 2 restricted)
    // - 3 attachments: 1 valid + checksum OK, 1 inaccessible, 1 checksum mismatch
    let valid_content = "tower-spec-v1-body";
    let valid_sha = sha256_str(valid_content);
    let sample_bundle = json!({
        "projects": [
            { "source_id": "tw-prj-1", "name": "Core Ops", "description": "ops", "author_source_id": "tw-m-1", "created_at_ms": 1700000000000_i64 },
            { "source_id": "tw-prj-2", "name": "Mobile Launch", "description": "mob", "author_source_id": "tw-m-2", "created_at_ms": 1700000001000_i64 }
        ],
        "lists": [
            { "source_id": "tw-lst-1", "project_source_id": "tw-prj-1", "name": "Backlog", "sort_order": 1 }
        ],
        "tasks": [
            { "source_id": "tw-tsk-1", "project_source_id": "tw-prj-1", "list_source_id": "tw-lst-1", "title": "Configure backup", "status": "open", "author_source_id": "tw-m-1", "created_at_ms": 1700000002000_i64 },
            { "source_id": "tw-tsk-2", "project_source_id": "tw-prj-2", "title": "Ship beta", "status": "open", "author_source_id": "tw-m-2", "created_at_ms": 1700000003000_i64 }
        ],
        "docs": [
            { "source_id": "tw-doc-1", "project_source_id": "tw-prj-1", "title": "Runbook", "content": "step 1", "author_source_id": "tw-m-1", "created_at_ms": 1700000004000_i64 }
        ],
        "members": [
            { "source_id": "tw-m-1", "display_name": "林晓", "email": "lin1@example.test", "password_hash": "secret-should-be-stripped" },
            { "source_id": "tw-m-2", "display_name": "林晓", "email": "lin2@example.test" },
            { "source_id": "tw-m-3", "display_name": "陈宁", "email": "chen@example.test" }
        ],
        "comments": [
            { "source_id": "tw-cmt-1", "project_source_id": "tw-prj-1", "target_type": "task", "target_source_id": "tw-tsk-1", "body": "verified", "author_source_id": "tw-m-1", "created_at_ms": 1700000005000_i64 }
        ],
        "attachments": [
            {
                "source_id": "tw-att-ok",
                "project_source_id": "tw-prj-1",
                "file_name": "spec.txt",
                "mime_type": "text/plain",
                "size_bytes": valid_content.len(),
                "sha256_hex": valid_sha,
                "content_utf8": valid_content,
                "accessible": true
            },
            {
                "source_id": "tw-att-denied",
                "project_source_id": "tw-prj-1",
                "file_name": "restricted.pdf",
                "mime_type": "application/pdf",
                "size_bytes": 4096,
                "accessible": false,
                "inaccessible_reason": "403 restricted attachment in Tower"
            },
            {
                "source_id": "tw-att-corrupt",
                "project_source_id": "tw-prj-1",
                "file_name": "corrupt.txt",
                "mime_type": "text/plain",
                "size_bytes": 5,
                "sha256_hex": "0000000000000000000000000000000000000000000000000000000000000000",
                "content_utf8": "hello",
                "accessible": true
            }
        ],
        "tables": [],
        "category_restrictions": {
            "tables": { "readable": false, "restricted_count": 2, "reason": "Tower API does not expose structured tables" }
        }
    });

    // Step 1: Inventory via local file channel
    let (st_inv, val_inv, _) = json_req(
        &app,
        "POST",
        "/api/v1/migrations/tower/inventory/from-file",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "bundle": sample_bundle })),
    )
    .await;
    assert_eq!(st_inv, StatusCode::OK, "inventory: {val_inv}");
    let batch_uid = val_inv["inventory"]["batch_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Step 2: Dry-run WITHOUT disambiguating duplicate display-name members -> must block commit!
    let (st_dr1, val_dr1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/dry-run"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "selected_project_source_ids": ["tw-prj-1"],
            "member_mappings": {},
            "conflict_strategy": "skip"
        })),
    )
    .await;
    assert_eq!(st_dr1, StatusCode::OK, "dry-run 1: {val_dr1}");
    let dr1 = &val_dr1["dry_run"];
    assert_eq!(
        dr1["can_commit"], false,
        "duplicate names must block commit"
    );
    assert_eq!(dr1["zero_business_writes"], true);
    assert_eq!(dr1["complete_migration_possible"], false);
    assert_eq!(dr1["ambiguous_member_names"], json!(["林晓"]));
    assert_eq!(dr1["categories"].as_array().unwrap().len(), 8);

    // Verify missing categories & inaccessible/corrupt attachments are NEVER counted in will_write_count
    let cats = dr1["categories"].as_array().unwrap();
    let tables_cat = cats.iter().find(|c| c["category"] == "tables").unwrap();
    assert_eq!(tables_cat["readable"], false);
    assert_eq!(tables_cat["will_write_count"], 0);
    assert_eq!(tables_cat["missing_or_restricted_count"], 2);
    assert_eq!(tables_cat["requires_local_supplement"], true);

    let att_cat = cats
        .iter()
        .find(|c| c["category"] == "attachments")
        .unwrap();
    assert_eq!(att_cat["source_count"], 3);
    assert_eq!(
        att_cat["will_write_count"], 1,
        "only 1 valid accessible attachment"
    );
    assert_eq!(
        att_cat["missing_or_restricted_count"], 2,
        "1 inaccessible + 1 checksum mismatch"
    );

    let proj_cat = cats.iter().find(|c| c["category"] == "projects").unwrap();
    assert_eq!(proj_cat["conflict_count"], 1);
    assert_eq!(proj_cat["skipped_count"], 1);
    assert_eq!(
        proj_cat["will_write_count"], 0,
        "skip strategy skips colliding Core Ops"
    );

    // Verify missing_manifest contains tables + both bad attachments
    let manifest = dr1["missing_manifest"].as_array().unwrap();
    assert!(manifest.iter().any(|m| m["category"] == "tables"));
    assert!(manifest.iter().any(|m| m["source_id"] == "tw-att-denied"));
    assert!(manifest.iter().any(|m| m["source_id"] == "tw-att-corrupt"));

    // Step 3: Dry-run WITH explicit member disambiguation & conflict_strategy = "rename"
    let (st_dr2, val_dr2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/dry-run"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "selected_project_source_ids": ["tw-prj-1"],
            "member_mappings": {
                "tw-m-1": admin_uid,
                "tw-m-2": "unmapped"
            },
            "conflict_strategy": "rename"
        })),
    )
    .await;
    assert_eq!(st_dr2, StatusCode::OK, "dry-run 2: {val_dr2}");
    let dr2 = &val_dr2["dry_run"];
    assert_eq!(
        dr2["can_commit"], true,
        "disambiguated mappings allow commit: {dr2}"
    );
    let hash2 = dr2["dry_run_hash"].as_str().unwrap().to_owned();
    assert!(!hash2.is_empty());

    let proj_cat2 = dr2["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["category"] == "projects")
        .unwrap();
    assert_eq!(proj_cat2["conflict_count"], 1);
    assert_eq!(proj_cat2["skipped_count"], 0);
    assert_eq!(
        proj_cat2["will_write_count"], 1,
        "rename strategy plans to write renamed project"
    );
    assert_eq!(dr2["conflicts"][0]["planned_action"], "rename");

    // Deterministic hash check: identical dry-run produces identical dry_run_hash
    let (st_dr3, val_dr3, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/dry-run"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "selected_project_source_ids": ["tw-prj-1"],
            "member_mappings": {
                "tw-m-1": admin_uid,
                "tw-m-2": "unmapped"
            },
            "conflict_strategy": "rename"
        })),
    )
    .await;
    assert_eq!(st_dr3, StatusCode::OK);
    assert_eq!(val_dr3["dry_run"]["dry_run_hash"].as_str().unwrap(), hash2);

    // Step 4: Invalid target user mapping must block commit
    let (st_dr4, val_dr4, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/migrations/tower/batches/{batch_uid}/dry-run"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "selected_project_source_ids": ["tw-prj-1"],
            "member_mappings": {
                "tw-m-1": "usr-nonexistent-999",
                "tw-m-2": "unmapped"
            },
            "conflict_strategy": "skip"
        })),
    )
    .await;
    assert_eq!(st_dr4, StatusCode::OK);
    assert_eq!(val_dr4["dry_run"]["can_commit"], false);

    // Step 5: Strict ZERO business table writes assertion
    let counts_after = business_table_counts(&pool).await;
    assert_eq!(
        counts_before, counts_after,
        "dry-run must NEVER write to any business tables"
    );
}
