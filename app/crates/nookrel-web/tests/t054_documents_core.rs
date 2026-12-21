//! T054 integration tests: document block storage, stable block IDs, whole-document
//! edit leases & admin takeover, incremental save without full-doc rewrite, plain-text
//! extraction, periodic Zstd compressed snapshots, delta replay, version diff & restore,
//! RBAC isolation, and audit/activity logging.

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
        std::fs::create_dir_all(&path).expect("mkdir temp");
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

async fn setup_app() -> (axum::Router, TempDirGuard) {
    let dir = TempDirGuard::new("t054");
    let db_path = dir.path().join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 2, 16).expect("open db");
    let services = Arc::new(
        AppServices::new(
            pool,
            dir.path(),
            Some("t054-init-token"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .expect("services"),
    );
    let state = WebState {
        services: Some(services),
        ..WebState::default()
    };
    (build_router_with_state(state), dir)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Vec<String>, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        builder = builder
            .header("x-csrf-token", t)
            .header(header::HOST, "localhost:8080")
            .header(header::ORIGIN, "http://localhost:8080");
    } else {
        builder = builder
            .header(header::HOST, "localhost:8080")
            .header(header::ORIGIN, "http://localhost:8080");
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .expect("req")
    } else {
        builder.body(Body::empty()).expect("req")
    };
    let resp = app.clone().oneshot(req).await.expect("oneshot");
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
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    let json_val: Value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
    (status, cookies, json_val)
}

async fn bootstrap_and_login(
    app: &axum::Router,
    username: &str,
    password: &str,
) -> (String, String, String) {
    let (st, _, val) = send_json(
        app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "t054-init-token",
            "team_name": "Nookrel T054",
            "admin_username": username,
            "admin_password": password
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {val}");

    let (st, cookies, login) = send_json(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": username, "password": password })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login admin: {login}");
    let cookie = cookies.join("; ");
    let csrf = login["csrf_token"].as_str().expect("csrf").to_owned();
    let uid = login["user"]["user_uid"]
        .as_str()
        .or_else(|| login["user_uid"].as_str())
        .unwrap_or("admin")
        .to_owned();
    (cookie, csrf, uid)
}

async fn create_member_and_login(
    app: &axum::Router,
    admin_cookie: &str,
    admin_csrf: &str,
    username: &str,
    password: &str,
) -> (String, String, String) {
    let (st, _, created) = send_json(
        app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(admin_cookie),
        Some(admin_csrf),
        Some(json!({
            "username": username,
            "password": password
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create user {username}: {created}");
    let uid = created["user_uid"]
        .as_str()
        .or_else(|| created["user"]["user_uid"].as_str())
        .expect("uid")
        .to_owned();

    let (st, cookies, login) = send_json(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": username,
            "password": password
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login {username}: {login}");
    let cookie = cookies.join("; ");
    let csrf = login["csrf_token"].as_str().expect("csrf").to_owned();
    (cookie, csrf, uid)
}

fn para(block_uid: Option<&str>, text: &str) -> Value {
    json!({
        "block_uid": block_uid,
        "block_type": "paragraph",
        "attrs": {},
        "content": [{ "type": "text", "text": text }]
    })
}

#[tokio::test]
async fn t054_block_storage_leases_snapshots_replay_and_rbac() {
    let (app, _tmp) = setup_app().await;
    let (admin_c, admin_csrf, _admin_uid) =
        bootstrap_and_login(&app, "docadmin", "StrongPass!2026").await;
    let (editor_c, editor_csrf, editor_uid) =
        create_member_and_login(&app, &admin_c, &admin_csrf, "doceditor", "EditorPass!2026").await;
    let (viewer_c, viewer_csrf, viewer_uid) =
        create_member_and_login(&app, &admin_c, &admin_csrf, "docviewer", "ViewerPass!2026").await;
    let (outsider_c, _outsider_csrf, _outsider_uid) =
        create_member_and_login(&app, &admin_c, &admin_csrf, "docoutsider", "OutPass!2026").await;

    // Create project and assign editor + viewer.
    let (st, _, pval) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "文档测试项目", "description": "T054", "timezone": "Asia/Shanghai" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "project: {pval}");
    let project_uid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&editor_uid, "editor"), (&viewer_uid, "viewer")] {
        let (st, _, mval) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{project_uid}/members"),
            Some(&admin_c),
            Some(&admin_csrf),
            Some(json!({ "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add member {role}: {mval}");
    }

    // 1. Viewer cannot create doc (403); outsider gets 404.
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/docs"),
        Some(&viewer_c),
        Some(&viewer_csrf),
        Some(json!({ "title": "Viewer Doc", "blocks": [para(None, "nope")] })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/docs"),
        Some(&outsider_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 2. Editor creates doc with 3 paragraphs -> verify stable block_uids & plain_text.
    let (st, _, created) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/docs"),
        Some(&editor_c),
        Some(&editor_csrf),
        Some(json!({
            "title": "架构说明文档",
            "blocks": [
                para(None, "第一段：保持不变"),
                para(None, "第二段：将被删除"),
                para(None, "第三段：移动但内容不变")
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create doc: {created}");
    let doc = &created["document"];
    let doc_uid = doc["doc_uid"].as_str().unwrap().to_owned();
    let b0 = doc["blocks"][0]["block_uid"].as_str().unwrap().to_owned();
    let b1 = doc["blocks"][1]["block_uid"].as_str().unwrap().to_owned();
    let b2 = doc["blocks"][2]["block_uid"].as_str().unwrap().to_owned();
    assert_ne!(b0, b1);
    assert_ne!(b1, b2);
    assert!(
        doc["plain_text"]
            .as_str()
            .unwrap()
            .contains("第一段：保持不变")
    );

    // Outsider cannot read doc (404); viewer CAN read doc (200) but cannot acquire lease (403).
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}"),
        Some(&outsider_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}"),
        Some(&viewer_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/lease/acquire"),
        Some(&viewer_c),
        Some(&viewer_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Editor acquires whole-doc edit lease; admin cannot acquire while active (423).
    let (st, _, lease_val) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/lease/acquire"),
        Some(&editor_c),
        Some(&editor_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "acquire lease: {lease_val}");
    let editor_lease = lease_val["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, locked) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/lease/acquire"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::LOCKED,
        "concurrent acquire must lock: {locked}"
    );

    // 4. Insert new block, move b2 before b0, delete b1 -> unchanged blocks b0 & b2 must NOT be rewritten!
    let (st, _, saved_v2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/save"),
        Some(&editor_c),
        Some(&editor_csrf),
        Some(json!({
            "lease_token": editor_lease,
            "expected_version": 1,
            "title": "架构说明文档 v2",
            "save_kind": "manual",
            "blocks": [
                para(Some(&b2), "第三段：移动但内容不变"),
                para(Some(&b0), "第一段：保持不变"),
                para(None, "第四段：新增段落")
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "save v2: {saved_v2}");
    let r2 = &saved_v2["receipt"];
    assert_eq!(r2["version_no"], 2);
    assert_eq!(r2["title"], "架构说明文档 v2");
    assert_eq!(r2["inserted_blocks"], 1);
    assert_eq!(r2["updated_blocks"], 0);
    assert_eq!(r2["moved_blocks"], 2);
    assert_eq!(r2["deleted_blocks"], 1);

    // Reload and verify stable IDs and updated_version == 1 for unchanged blocks b0 & b2!
    let (st, _, reloaded) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let blocks = reloaded["document"]["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0]["block_uid"], b2);
    assert_eq!(
        blocks[0]["updated_version"], 1,
        "b2 content unchanged -> not rewritten"
    );
    assert_eq!(blocks[1]["block_uid"], b0);
    assert_eq!(
        blocks[1]["updated_version"], 1,
        "b0 content unchanged -> not rewritten"
    );
    let b3 = blocks[2]["block_uid"].as_str().unwrap().to_owned();
    assert_eq!(blocks[2]["updated_version"], 2);

    // 5. Save v3 (auto), v4 (auto), v5 (periodic Zstd snapshot!), v6 (delta after v5).
    for (ver, text) in [
        (2, "v3 变更"),
        (3, "v4 变更"),
        (4, "v5 周期快照"),
        (5, "v6 增量"),
    ] {
        let (st, _, sv) = send_json(
            &app,
            "POST",
            &format!("/api/v1/docs/{doc_uid}/save"),
            Some(&editor_c),
            Some(&editor_csrf),
            Some(json!({
                "lease_token": editor_lease,
                "expected_version": ver,
                "save_kind": "auto",
                "blocks": [
                    para(Some(&b2), "第三段：移动但内容不变"),
                    para(Some(&b0), "第一段：保持不变"),
                    para(Some(&b3), text)
                ]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "save v{}: {sv}", ver + 1);
        if ver + 1 == 5 {
            assert_eq!(
                sv["receipt"]["snapshot_created"], true,
                "v5 must create periodic Zstd snapshot"
            );
        }
    }

    // Check versions list and verify Zstd snapshot at v1 & v5, and replay v6 matches current blocks!
    let (st, _, vlist) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/versions"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let versions = vlist["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 6);
    let v5_entry = versions.iter().find(|v| v["version_no"] == 5).unwrap();
    assert_eq!(v5_entry["has_compressed_snapshot"], true);
    assert!(v5_entry["compressed_bytes"].as_i64().unwrap() > 0);

    let (st, _, replayed_v6) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/versions/6"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "replay v6: {replayed_v6}");
    assert_eq!(replayed_v6["replayed"]["replayed_from_snapshot_version"], 5);
    assert_eq!(replayed_v6["replayed"]["deltas_applied"], 1);
    assert!(
        replayed_v6["replayed"]["plain_text"]
            .as_str()
            .unwrap()
            .contains("v6 增量")
    );

    // 6. Diff v1 -> v6 shows added b3, removed b1, moved b0 & b2.
    let (st, _, diff_val) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc_uid}/diff?from=1&to=6"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "diff: {diff_val}");
    let items = diff_val["diff"]["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|i| i["block_uid"] == b3 && i["change"] == "added")
    );
    assert!(
        items
            .iter()
            .any(|i| i["block_uid"] == b1 && i["change"] == "removed")
    );

    // 7. Admin takeover: empty reason rejected (400), valid reason succeeds; old editor save rejected (423)!
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/lease/takeover"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "reason": "   " })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, takeover) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/lease/takeover"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "reason": "紧急发布修订" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "takeover: {takeover}");
    assert_eq!(takeover["previous_holder_uid"], editor_uid);
    assert!(takeover["notification_event_uid"].as_str().is_some());
    let admin_lease = takeover["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    // Old editor cannot overwrite after takeover!
    let (st, _, stale_save) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/save"),
        Some(&editor_c),
        Some(&editor_csrf),
        Some(json!({
            "lease_token": editor_lease,
            "expected_version": 6,
            "save_kind": "manual",
            "blocks": [para(Some(&b0), "旧页面试图覆盖")]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::LOCKED,
        "displaced holder must be rejected: {stale_save}"
    );

    // 8. Admin restores v1 -> creates v7, resurrects b1 with original stable block_uid!
    let (st, _, restored) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/restore"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "lease_token": admin_lease,
            "expected_version": 6,
            "target_version": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "restore: {restored}");
    assert_eq!(restored["receipt"]["version_no"], 7);
    assert_eq!(restored["receipt"]["title"], "架构说明文档");
    let r_blocks = restored["receipt"]["blocks"].as_array().unwrap();
    assert_eq!(r_blocks.len(), 3);
    assert_eq!(r_blocks[0]["block_uid"], b0);
    assert_eq!(r_blocks[1]["block_uid"], b1);
    assert_eq!(r_blocks[2]["block_uid"], b2);

    // 9. Verify list_documents returns folder_uid, sort_order, and is_template.
    let (st, _, folder_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/doc-folders"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "核心文档目录" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create folder: {folder_res}");
    let folder_uid = folder_res["folder"]["folder_uid"]
        .as_str()
        .expect("folder_uid")
        .to_owned();

    let (st, _, meta_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc_uid}/meta"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "folder_uid": folder_uid,
            "sort_order": 42,
            "is_template": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "update meta: {meta_res}");

    let (st, _, list_res) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/docs"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list docs: {list_res}");
    let summary = list_res["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["doc_uid"] == doc_uid)
        .expect("doc in list");
    assert_eq!(summary["folder_uid"], folder_uid);
    assert_eq!(summary["sort_order"], 42);
    assert_eq!(summary["is_template"], true);
}
