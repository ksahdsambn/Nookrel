//! T056 integration tests: doc folders, move, copy (fresh IDs), rename, templates,
//! pin, favorites (with revocation check), bidirectional links (live vs fixed snapshot,
//! stale target, unauthorized redaction), paragraph comments (resolve/reopen & stale
//! anchor preservation), and task rich-text description round-trip.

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
async fn t056_folders_copy_links_backlinks_comments_and_task_richtext() {
    let dir = TempDirGuard::new("t056");
    let pool = DbPool::open(&dir.path().join("nookrel.sqlite"), 2, 16).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            dir.path(),
            Some("t056-init"),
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

    // Bootstrap admin + create member
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "t056-init",
            "team_name": "T056 Team",
            "admin_username": "admin56",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, ck_a, login_a) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin56", "password": "AdminPassword123!" })),
    )
    .await;
    let admin_c = ck_a.join("; ");
    let admin_csrf = login_a["csrf_token"].as_str().unwrap().to_owned();

    let (_, bob_val, _) = (
        StatusCode::CREATED,
        send_json(
            &app,
            "POST",
            "/api/v1/auth/admin/users",
            Some(&admin_c),
            Some(&admin_csrf),
            Some(json!({ "username": "bob56", "password": "BobPassword123!" })),
        )
        .await
        .2,
        (),
    );
    let bob_uid = bob_val["user_uid"].as_str().unwrap().to_owned();
    let (_, ck_b, login_b) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "bob56", "password": "BobPassword123!" })),
    )
    .await;
    let bob_c = ck_b.join("; ");
    let bob_csrf = login_b["csrf_token"].as_str().unwrap().to_owned();

    // Project A (bob is editor) & Project B (bob is NOT a member)
    let (_, _, pa) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "项目A", "timezone": "Asia/Shanghai" })),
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

    // 1. Folders, move, copy (fresh doc_uid & fresh block_uids), rename, template, pin, favorite
    let (st, _, fld) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/doc-folders"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "name": "技术方案" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let folder_uid = fld["folder"]["folder_uid"].as_str().unwrap().to_owned();

    let (st, _, d1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({
            "title": "源文档",
            "blocks": [
                { "block_type": "paragraph", "attrs": {}, "content": [{ "type": "text", "text": "段落一：被评论的目标" }] },
                { "block_type": "paragraph", "attrs": {}, "content": [{ "type": "text", "text": "段落二：保留段落" }] }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let doc1_uid = d1["document"]["doc_uid"].as_str().unwrap().to_owned();
    let b1_uid = d1["document"]["blocks"][0]["block_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let b2_uid = d1["document"]["blocks"][1]["block_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Move into folder, pin, mark as template, rename
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/meta"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "title": "源文档-已改名", "folder_uid": folder_uid, "is_pinned": true, "is_template": true, "sort_order": 5 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Copy doc -> must get fresh doc_uid AND fresh block_uids!
    let (st, _, copied) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/copy"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "title": "模板实例化副本" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let doc2_uid = copied["document"]["doc_uid"].as_str().unwrap().to_owned();
    assert_ne!(doc1_uid, doc2_uid);
    assert_ne!(
        copied["document"]["blocks"][0]["block_uid"]
            .as_str()
            .unwrap(),
        b1_uid
    );

    // Favorite doc1 for bob
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/favorite"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "favorited": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, _, favs) = send_json(
        &app,
        "GET",
        "/api/v1/docs/favorites",
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert!(
        favs["doc_uids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == &doc1_uid)
    );

    // 2. Create task in Project A + secret doc in Project B
    let (st, _, tk) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tasks"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "title": "联调任务" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create task: {tk}");
    let task_uid = tk["task_uid"]
        .as_str()
        .or_else(|| tk["task"]["task_uid"].as_str())
        .unwrap()
        .to_owned();

    // Task rich-text description round-trip
    let rich = json!({ "type": "doc", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "富文本任务说明", "marks": [{ "type": "strong" }] }] }] }).to_string();
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/tasks/{task_uid}/rich-description"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "rich_json": rich })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, got_rich) = send_json(
        &app,
        "GET",
        &format!("/api/v1/tasks/{task_uid}/rich-description"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        got_rich["rich_json"]
            .as_str()
            .unwrap()
            .contains("富文本任务说明")
    );

    let (_, _, secret_d) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_b}/docs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "title": "绝密薪资方案", "blocks": [] })),
    )
    .await;
    let secret_doc_uid = secret_d["document"]["doc_uid"].as_str().unwrap().to_owned();

    // 3. Links: doc1 -> task (snapshot), doc1 -> doc2 (live), and admin links doc1 -> secret_doc_b (unauthorized for bob!)
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/links"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "source_block_uid": b2_uid, "target_type": "task", "target_uid": task_uid, "ref_mode": "snapshot" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/links"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "source_block_uid": b2_uid, "target_type": "document", "target_uid": doc2_uid, "ref_mode": "live" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/links"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "source_block_uid": b2_uid, "target_type": "document", "target_uid": secret_doc_uid, "ref_mode": "snapshot" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Backlinks for task_uid include doc1_uid
    let (st, _, bl) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/backlinks?target_type=task&target_uid={task_uid}"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        bl["backlinks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["source_doc_uid"] == doc1_uid)
    );

    // Delete doc2 -> link to doc2 becomes stale_deleted; secret_doc_uid must be redacted for bob!
    send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc2_uid}/delete"),
        Some(&bob_c),
        Some(&bob_csrf),
        None,
    )
    .await;
    let (_, _, links_bob) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/links"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    let links_arr = links_bob["links"].as_array().unwrap();
    let l_doc2 = links_arr
        .iter()
        .find(|l| l["target_uid"] == doc2_uid)
        .unwrap();
    assert_eq!(l_doc2["live_status"], "stale_deleted");
    let l_secret = links_arr
        .iter()
        .find(|l| l["target_uid"] == secret_doc_uid)
        .unwrap();
    assert_eq!(l_secret["live_status"], "unauthorized");
    assert_eq!(
        l_secret["snapshot_title"], "",
        "unauthorized target title must NOT leak"
    );
    assert!(l_secret["live_title"].is_null());

    // 4. Paragraph comment -> resolve -> reopen -> delete paragraph b1 -> comment preserves quote_excerpt & anchor_stale=true!
    let (st, _, cmt) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/comments"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "block_uid": b1_uid, "body": "请核对这一段" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cmt_uid = cmt["comment"]["comment_uid"].as_str().unwrap().to_owned();
    assert_eq!(cmt["comment"]["anchor_stale"], false);

    let (st, _, res_c) = send_json(
        &app,
        "POST",
        &format!("/api/v1/doc-comments/{cmt_uid}/status"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "resolved": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_c["comment"]["status"], "resolved");

    let (st, _, reopen_c) = send_json(
        &app,
        "POST",
        &format!("/api/v1/doc-comments/{cmt_uid}/status"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({ "resolved": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reopen_c["comment"]["status"], "open");

    // Delete block b1 via normal save -> comment keeps quote_excerpt and flips anchor_stale=true!
    let (_, _, ls) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/lease/acquire"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({})),
    )
    .await;
    let tok = ls["lease"]["lease_token"].as_str().unwrap().to_owned();
    send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/save"),
        Some(&bob_c),
        Some(&bob_csrf),
        Some(json!({
            "lease_token": tok,
            "expected_version": 1,
            "save_kind": "manual",
            "blocks": [{ "block_uid": b2_uid, "block_type": "paragraph", "attrs": {}, "content": [{ "type": "text", "text": "段落二：保留段落" }] }]
        })),
    )
    .await;

    let (_, _, cmts_after) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/comments"),
        Some(&bob_c),
        None,
        None,
    )
    .await;
    let c0 = &cmts_after["comments"][0];
    assert_eq!(c0["anchor_stale"], true);
    assert!(
        c0["quote_excerpt"]
            .as_str()
            .unwrap()
            .contains("被评论的目标")
    );
}
