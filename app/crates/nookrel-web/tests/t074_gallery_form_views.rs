//! T074 integration tests: Gallery View & In-Project Form View (with Idempotency Receipt)
//!
//! Covers the 3 T074 REST routes + cross-5-view identity + T071 common view lifecycle regression
//! on both `gallery` and `form` views:
//! - `GET  /api/v1/projects/{project_uid}/tables/{table_uid}/views/gallery`
//! - `GET  /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/form`
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/form/submit`

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

/// Minimal valid 1x1 transparent PNG image (67 bytes).
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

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

async fn make_app() -> (axum::Router, Arc<AppServices>, TempDirGuard) {
    let tmp = TempDirGuard::new("t074");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t074"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_json_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, String, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b
            .header("x-csrf-token", t)
            .header(header::ORIGIN, "http://localhost")
            .header(header::HOST, "localhost");
    }
    let req = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        b.body(Body::from(v.to_string())).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .next()
        .and_then(|s| s.split(';').next())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, raw, val)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (st, ck, _, val) = send_json_raw(app, method, uri, cookie, csrf, body).await;
    (st, ck, val)
}

async fn upload_png_file(
    app: &axum::Router,
    puid: &str,
    cookie: &str,
    csrf: &str,
    file_name: &str,
) -> String {
    let bytes = TINY_PNG.to_vec();
    let b3 = nookrel_domain::blake3_hex(&bytes);
    let (st, _, up_sess) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{puid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": file_name,
            "declared_mime": "image/png",
            "total_size_bytes": bytes.len() as i64,
            "chunk_size_bytes": 1024,
            "expected_blake3": b3
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create upload {file_name} failed: {up_sess}"
    );
    let suid = up_sess["session_uid"].as_str().unwrap().to_owned();

    let chunk_req = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/projects/{puid}/uploads/{suid}/chunks/0"))
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::ORIGIN, "http://localhost")
        .header(header::HOST, "localhost")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .unwrap();
    let chunk_resp = app.clone().oneshot(chunk_req).await.unwrap();
    assert_eq!(chunk_resp.status(), StatusCode::OK, "upload chunk failed");

    let (st, _, done) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{puid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "complete upload {file_name} failed: {done}"
    );
    done["file_uid"].as_str().unwrap().to_owned()
}

async fn login_user(app: &axum::Router, username: &str) -> (String, String, String) {
    let (st, ck, body) = send_json(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": username, "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login {username} failed: {body}");
    (
        ck.unwrap(),
        body["csrf_token"].as_str().unwrap().to_owned(),
        body["user"]["user_uid"].as_str().unwrap().to_owned(),
    )
}

fn find_card<'a>(payload: &'a Value, record_uid: &str) -> &'a Value {
    payload["cards"]
        .as_array()
        .expect("cards array")
        .iter()
        .find(|c| c["record_uid"].as_str() == Some(record_uid))
        .unwrap_or_else(|| panic!("card `{record_uid}` not found in gallery payload: {payload}"))
}

fn find_view<'a>(views_payload: &'a Value, view_uid: &str) -> Option<&'a Value> {
    views_payload["views"]
        .as_array()
        .expect("views array")
        .iter()
        .find(|v| v["view_uid"].as_str() == Some(view_uid))
}

async fn total_record_count(
    app: &axum::Router,
    puid: &str,
    tuid: &str,
    cookie: &str,
    csrf: &str,
) -> usize {
    let (st, _, res) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/query"),
        Some(cookie),
        Some(csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "query records count failed: {res}");
    res["total_matched"].as_u64().unwrap() as usize
}

#[tokio::test]
async fn t074_gallery_form_idempotency_cross_5_views_and_t071_lifecycle() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor + viewer + outsider
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t074",
            "team_name": "Nookrel T074 Team",
            "admin_username": "owner74",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf, _owner_uid) = login_user(&app, "owner74").await;

    let mut created_uids = Vec::new();
    for uname in ["editor74", "viewer74", "outsider74"] {
        let (st, _, u) = send_json(
            &app,
            "POST",
            "/api/v1/auth/admin/users",
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "username": uname, "password": "Password123!@#" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create {uname} failed: {u}");
        created_uids.push(u["user_uid"].as_str().unwrap().to_owned());
    }
    let (ed_uid, viewer_uid, _outsider_uid) = (
        created_uids[0].clone(),
        created_uids[1].clone(),
        created_uids[2].clone(),
    );

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T074 Gallery & Form Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&ed_uid, "editor"), (&viewer_uid, "viewer")] {
        let (st, _, resp) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_kind": "human", "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add member {role} failed: {resp}");
    }

    let (ed_c, ed_csrf, _) = login_user(&app, "editor74").await;
    let (vw_c, vw_csrf, _) = login_user(&app, "viewer74").await;
    let (out_c, _out_csrf, _) = login_user(&app, "outsider74").await;

    // 2. Create main table supporting all 5 views (Grid, Kanban, Calendar, Gallery, Form)
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T074 Product Launches",
            "fields": [
                { "name": "Title", "field_type": "text", "is_primary": true, "is_required": true },
                {
                    "name": "Status",
                    "field_type": "status",
                    "default_value": "todo",
                    "config": {
                        "options": [
                            { "id": "todo", "label": "To Do", "color": "#64748b" },
                            { "id": "in_progress", "label": "In Progress", "color": "#2563eb" },
                            { "id": "done", "label": "Done", "color": "#16a34a" }
                        ]
                    }
                },
                { "name": "Due Date", "field_type": "date", "is_indexed": true },
                {
                    "name": "Priority",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "id": "p0", "label": "P0 Critical", "color": "#dc2626" },
                            { "id": "p1", "label": "P1 High", "color": "#ea580c" },
                            { "id": "p2", "label": "P2 Normal", "color": "#0284c7" }
                        ]
                    }
                },
                { "name": "Ticket Code", "field_type": "text", "is_unique": true, "is_indexed": true },
                { "name": "Summary Note", "field_type": "text", "description": "Default note help" },
                { "name": "Cover Asset", "field_type": "attachment" },
                { "name": "Seq", "field_type": "auto_number" },
                { "name": "Secret Margin", "field_type": "text" },
                { "name": "Locked Review", "field_type": "text" },
                { "name": "Secret Attachment", "field_type": "attachment" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_status = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_due = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_priority = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_ticket = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_note = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let _f_cover = fields[6]["field_uid"].as_str().unwrap().to_owned();
    let f_seq = fields[7]["field_uid"].as_str().unwrap().to_owned();
    let f_secret_margin = fields[8]["field_uid"].as_str().unwrap().to_owned();
    let f_locked_review = fields[9]["field_uid"].as_str().unwrap().to_owned();
    let f_secret_att = fields[10]["field_uid"].as_str().unwrap().to_owned();

    // Configure sensitive policies
    let admin_only_sensitive = json!({
        "sensitive_policy": {
            "enabled": true,
            "classification": "confidential",
            "allow_view_roles": ["project_admin", "team_owner"],
            "allow_edit_roles": ["team_owner"],
            "allow_export_roles": ["team_owner"],
            "allow_outbound": false,
            "allow_model": false,
            "allow_agent": false
        }
    });
    let editor_view_only_sensitive = json!({
        "sensitive_policy": {
            "enabled": true,
            "classification": "internal",
            "allow_view_roles": ["editor", "project_admin", "team_owner"],
            "allow_edit_roles": ["team_owner"],
            "allow_export_roles": ["team_owner"],
            "allow_outbound": false,
            "allow_model": false,
            "allow_agent": false
        }
    });

    for (fuid, policy) in [
        (&f_secret_margin, &admin_only_sensitive),
        (&f_secret_att, &admin_only_sensitive),
        (&f_locked_review, &editor_view_only_sensitive),
    ] {
        let (st, _, res) = send_json(
            &app,
            "PATCH",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{fuid}"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "config": policy })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "set sensitive policy on {fuid}: {res}");
    }

    // 3. Upload real PNG project files and attach to records
    let hero_file_uid = upload_png_file(&app, &puid, &ed_c, &ed_csrf, "hero-cover.png").await;
    let secret_file_uid =
        upload_png_file(&app, &puid, &own_c, &own_csrf, "classified-cover.png").await;

    let (st, _, rec1_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                f_title.clone(): "Hero Launch Alpha",
                f_status.clone(): "in_progress",
                f_due.clone(): "2026-07-10",
                f_priority.clone(): "p1",
                f_ticket.clone(): "TKT-001",
                f_note.clone(): "Gallery showcase record",
                f_secret_margin.clone(): "TOP-SECRET-MARGIN-74",
                f_locked_review.clone(): "LOCKED-REVIEW-74"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create R1 failed: {rec1_resp}");
    let r1 = rec1_resp["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Attach hero-cover.png to R1 (general record attachment -> resolved via tbl_record_attachments fallback)
    let (st, _, att1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r1}/attachments"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "file_uid": hero_file_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "attach hero png failed: {att1}");

    // Create R2 with an attachment bound ONLY to hidden sensitive attachment field `f_secret_att`
    let (st, _, rec2_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                f_title.clone(): "Internal Launch Beta",
                f_status.clone(): "todo",
                f_due.clone(): "2026-07-20",
                f_priority.clone(): "p2",
                f_ticket.clone(): "TKT-002",
                f_secret_margin.clone(): "BETA-SECRET-MARGIN"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create R2 failed: {rec2_resp}");
    let r2 = rec2_resp["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, att2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r2}/attachments"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "file_uid": secret_file_uid, "field_uid": f_secret_att })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "attach classified png failed: {att2}"
    );

    let views_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views");
    let gallery_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views/gallery");

    // 4. Create shared & personal Gallery views and verify cover, summary, sensitive stripping, pagination, isolation
    let (st, _, shared_gal) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "Launch Media Gallery",
            "view_type": "gallery",
            "scope": "shared",
            "allow_editor_update": false,
            "config": {
                "gallery": {
                    "summary_field_uids": [f_status, f_priority, f_secret_margin],
                    "cover_fit": "cover"
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create shared gallery view failed: {shared_gal}"
    );
    let shared_gal_uid = shared_gal["view"]["view_uid"].as_str().unwrap().to_owned();

    // Owner query of shared gallery view
    let (st, _, _, own_gal) = send_json_raw(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={shared_gal_uid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "owner gallery query failed: {own_gal}");
    assert_eq!(own_gal["table_uid"], tuid);
    assert_eq!(own_gal["view_uid"], shared_gal_uid);
    assert_eq!(own_gal["total_matched"], 2);
    assert_eq!(
        own_gal["summary_field_uids"],
        json!([f_status, f_priority, f_secret_margin])
    );

    let expected_hero_url = format!("/api/v1/projects/{puid}/files/{hero_file_uid}/preview");
    let own_r1 = find_card(&own_gal, &r1);
    assert_eq!(own_r1["title"], "Hero Launch Alpha");
    assert_eq!(own_r1["cover_file_uid"], hero_file_uid);
    assert_eq!(own_r1["cover_url"], expected_hero_url);
    assert_eq!(own_r1["cover_name"], "hero-cover.png");
    assert_eq!(own_r1["values"][&f_secret_margin], "TOP-SECRET-MARGIN-74");

    // Verify cover_url actually serves a 200 preview response!
    let preview_req = Request::builder()
        .method("GET")
        .uri(expected_hero_url.as_str())
        .header(header::COOKIE, vw_c.as_str())
        .body(Body::empty())
        .unwrap();
    let preview_resp = app.clone().oneshot(preview_req).await.unwrap();
    assert_eq!(
        preview_resp.status(),
        StatusCode::OK,
        "cover_url preview endpoint must serve 200 OK"
    );

    // Owner sees R2's sensitive attachment cover
    let own_r2 = find_card(&own_gal, &r2);
    assert_eq!(own_r2["cover_file_uid"], secret_file_uid);

    // Viewer query of shared gallery view: strips sensitive columns AND hides sensitive-bound attachment cover!
    let (st, _, raw_vw_gal, vw_gal) = send_json_raw(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={shared_gal_uid}"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "viewer gallery query failed: {vw_gal}");
    assert_eq!(vw_gal["summary_field_uids"], json!([f_status, f_priority]));
    assert!(
        !raw_vw_gal.contains("TOP-SECRET-MARGIN-74"),
        "viewer gallery MUST NOT leak sensitive margin"
    );
    assert!(
        !raw_vw_gal.contains("LOCKED-REVIEW-74"),
        "viewer gallery MUST NOT leak locked review"
    );
    assert!(
        !raw_vw_gal.contains(&secret_file_uid) && !raw_vw_gal.contains("classified-cover.png"),
        "viewer gallery MUST NOT leak attachment bound to hidden sensitive field"
    );
    let vw_r1 = find_card(&vw_gal, &r1);
    assert_eq!(vw_r1["title"], "Hero Launch Alpha");
    assert_eq!(vw_r1["cover_file_uid"], hero_file_uid);
    assert_eq!(vw_r1["cover_url"], expected_hero_url);
    assert!(vw_r1["values"].get(&f_secret_margin).is_none());
    assert!(vw_r1["values"].get(&f_locked_review).is_none());
    assert_eq!(
        vw_r1["summary"],
        json!([[f_status, "in_progress"], [f_priority, "p1"]])
    );

    let vw_r2 = find_card(&vw_gal, &r2);
    assert!(
        vw_r2["cover_file_uid"].is_null(),
        "R2 sensitive attachment cover must be hidden from viewer: {vw_r2}"
    );
    assert!(vw_r2["cover_url"].is_null());
    assert!(vw_r2["cover_name"].is_null());

    // Gallery pagination (limit=1 + next_cursor)
    let (st, _, page1) = send_json(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={shared_gal_uid}&limit=1"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page1["cards"].as_array().unwrap().len(), 1);
    assert_eq!(page1["has_more"], true);
    let next_cursor = page1["next_cursor"].as_str().unwrap();
    let (st, _, page2) = send_json(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={shared_gal_uid}&limit=1&cursor={next_cursor}"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(page2["cards"].as_array().unwrap().len(), 1);
    assert_eq!(page2["has_more"], false);
    assert_ne!(
        page1["cards"][0]["record_uid"],
        page2["cards"][0]["record_uid"]
    );

    // Sensitive primary field redaction on Gallery card.title
    let (st, _, vault_tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T074 Confidential Gallery Vault",
            "fields": [
                { "name": "Vault Secret", "field_type": "text", "is_primary": true, "is_required": true }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let vault_tuid = vault_tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let vault_prim = vault_tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{vault_tuid}/fields/{vault_prim}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": admin_only_sensitive })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, vault_rec) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{vault_tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { vault_prim.clone(): "ULTRA-SECRET-PRIMARY-TITLE" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let vault_ruid = vault_rec["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, raw_vw_vault, vw_vault) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{vault_tuid}/views/gallery"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_vw_vault.contains("ULTRA-SECRET-PRIMARY-TITLE"),
        "viewer gallery MUST redact sensitive primary field title"
    );
    assert_eq!(vw_vault["cards"][0]["title"], vault_ruid);
    assert!(vw_vault["cards"][0]["values"].get(&vault_prim).is_none());

    // 5. Form View Schema & Submit (defaults, required_override, RBAC, validation, idempotency)
    // Calling GET /form on a gallery view -> 400 table.form.not_form_view
    let (st, _, not_form_err) = send_json(
        &app,
        "GET",
        &format!("{views_uri}/{shared_gal_uid}/form"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(not_form_err["message_id"], "table.form.not_form_view");

    // Create shared Form view with default_override, help_text, and required_override
    let (st, _, shared_form) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "Launch Intake Form",
            "view_type": "form",
            "scope": "shared",
            "allow_editor_update": false,
            "config": {
                "form": {
                    "title": "Submit Launch Item",
                    "description": "In-project launch intake",
                    "fields": [
                        {
                            "field_uid": f_status,
                            "visible": true,
                            "default_override": "in_progress",
                            "help_text": "Workflow stage (defaults to In Progress)"
                        },
                        {
                            "field_uid": f_priority,
                            "visible": true,
                            "required_override": true,
                            "help_text": "Select launch urgency"
                        },
                        {
                            "field_uid": f_note,
                            "visible": true,
                            "help_text": "Describe release scope"
                        },
                        {
                            "field_uid": f_secret_margin,
                            "visible": true
                        },
                        {
                            "field_uid": f_locked_review,
                            "visible": true
                        }
                    ]
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create shared form view failed: {shared_form}"
    );
    let form_vuid = shared_form["view"]["view_uid"].as_str().unwrap().to_owned();
    let form_schema_uri = format!("{views_uri}/{form_vuid}/form");
    let form_submit_uri = format!("{views_uri}/{form_vuid}/form/submit");

    // Non-member outsider -> 404
    let (st, _, _) = send_json(&app, "GET", &form_schema_uri, Some(&out_c), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Owner schema: can_submit=true, auto_number omitted, defaults/required_override/help_text exposed
    let (st, _, own_schema) =
        send_json(&app, "GET", &form_schema_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK, "owner form schema failed: {own_schema}");
    assert_eq!(own_schema["can_submit"], true);
    assert_eq!(own_schema["title"], "Submit Launch Item");
    assert_eq!(own_schema["description"], "In-project launch intake");
    let own_fields = own_schema["fields"].as_array().unwrap();
    assert!(
        !own_fields.iter().any(|f| f["field_uid"] == f_seq),
        "readonly auto_number field must be omitted from form schema"
    );
    let prio_desc = own_fields
        .iter()
        .find(|f| f["field_uid"] == f_priority)
        .expect("priority descriptor");
    assert_eq!(prio_desc["is_required"], true);
    assert_eq!(prio_desc["help_text"], "Select launch urgency");
    let status_desc = own_fields
        .iter()
        .find(|f| f["field_uid"] == f_status)
        .expect("status descriptor");
    assert_eq!(status_desc["default_value"], "in_progress");
    assert_eq!(
        status_desc["help_text"],
        "Workflow stage (defaults to In Progress)"
    );
    assert!(own_fields.iter().any(|f| f["field_uid"] == f_secret_margin));
    assert!(own_fields.iter().any(|f| f["field_uid"] == f_locked_review));

    // Editor schema: can_submit=true, omits BOTH hidden & view-only non-editable sensitive fields
    let (st, _, ed_schema) =
        send_json(&app, "GET", &form_schema_uri, Some(&ed_c), None, None).await;
    assert_eq!(st, StatusCode::OK, "editor form schema failed: {ed_schema}");
    assert_eq!(ed_schema["can_submit"], true);
    let ed_fields = ed_schema["fields"].as_array().unwrap();
    assert!(!ed_fields.iter().any(|f| f["field_uid"] == f_seq));
    assert!(
        !ed_fields.iter().any(|f| f["field_uid"] == f_secret_margin),
        "hidden sensitive field must be omitted for editor"
    );
    assert!(
        !ed_fields.iter().any(|f| f["field_uid"] == f_locked_review),
        "view-only non-editable sensitive field must be omitted for editor"
    );
    assert!(ed_fields.iter().any(|f| f["field_uid"] == f_title));
    assert!(ed_fields.iter().any(|f| f["field_uid"] == f_priority));

    // Viewer schema: can_submit=false, omits ALL sensitive & readonly fields
    let (st, _, vw_schema) =
        send_json(&app, "GET", &form_schema_uri, Some(&vw_c), None, None).await;
    assert_eq!(st, StatusCode::OK, "viewer form schema failed: {vw_schema}");
    assert_eq!(vw_schema["can_submit"], false);
    let vw_fields = vw_schema["fields"].as_array().unwrap();
    assert!(
        vw_fields.iter().any(|f| f["field_uid"] == f_title),
        "viewer should still see non-sensitive form inputs in read-only schema preview"
    );
    assert!(!vw_fields.iter().any(|f| f["field_uid"] == f_seq));
    assert!(!vw_fields.iter().any(|f| f["field_uid"] == f_secret_margin));
    assert!(!vw_fields.iter().any(|f| f["field_uid"] == f_locked_review));
    assert!(!vw_fields.iter().any(|f| f["field_uid"] == f_secret_att));

    let count_before = total_record_count(&app, &puid, &tuid, &own_c, &own_csrf).await;
    assert_eq!(count_before, 2);

    // Missing CSRF -> 403
    let (st, _, _) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        None,
        Some(json!({
            "idempotency_key": "idem-no-csrf",
            "values": { f_title.clone(): "No CSRF", f_priority.clone(): "p0" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Invalid (blank) idempotency_key -> 400
    let (st, _, bad_idem) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "idempotency_key": "   ",
            "values": { f_title.clone(): "Blank Idem", f_priority.clone(): "p0" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(bad_idem["message_id"], "table.form.idempotency_key_invalid");

    // Missing form required_override field (f_priority) -> 400 and record count unchanged
    let (st, _, missing_req) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "idempotency_key": "idem-missing-prio",
            "values": { f_title.clone(): "Missing Priority" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "missing required_override must return 400: {missing_req}"
    );
    assert_eq!(missing_req["message_id"], "table.form.field_required");
    assert_eq!(
        total_record_count(&app, &puid, &tuid, &own_c, &own_csrf).await,
        count_before
    );

    // Writing to readonly auto_number field -> 400
    let (st, _, ro_err) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "idempotency_key": "idem-readonly",
            "values": {
                f_title.clone(): "Readonly Write",
                f_priority.clone(): "p0",
                f_seq.clone(): 999
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "readonly write: {ro_err}");
    assert_eq!(ro_err["message_id"], "table.field.system_readonly");

    // Editor attempting to write non-editable sensitive field -> 403
    let (st, _, sens_err) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "idempotency_key": "idem-sensitive-write",
            "values": {
                f_title.clone(): "Sensitive Write Attempt",
                f_priority.clone(): "p0",
                f_locked_review.clone(): "FORGED"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "non-editable sensitive write must be 403: {sens_err}"
    );
    assert_eq!(sens_err["message_id"], "tables.sensitive.forbidden");

    // Duplicate unique field value ("TKT-001" already used by R1) -> 409 Conflict
    let (st, _, uniq_err) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "idempotency_key": "idem-dup-unique",
            "values": {
                f_title.clone(): "Unique Collision",
                f_priority.clone(): "p0",
                f_ticket.clone(): "TKT-001"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "unique violation on form submit must return 409: {uniq_err}"
    );
    assert_eq!(uniq_err["message_id"], "table.field.unique_violation");
    assert_eq!(
        total_record_count(&app, &puid, &tuid, &own_c, &own_csrf).await,
        count_before
    );

    // Viewer attempting POST /form/submit -> 403 and zero records created
    let (st, _, vw_sub_err) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "idempotency_key": "idem-viewer-attempt",
            "values": {
                f_title.clone(): "Viewer Forbidden Record",
                f_priority.clone(): "p0"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer form submit must return 403: {vw_sub_err}"
    );
    assert_eq!(
        total_record_count(&app, &puid, &tuid, &own_c, &own_csrf).await,
        count_before
    );

    // 6. Valid Form Submission -> 201 Created + Idempotent Re-Submission -> 200 OK
    let valid_submit_body = json!({
        "idempotency_key": "idem-001",
        "values": {
            f_title.clone(): "Form Created Launch",
            f_due.clone(): "2026-07-15",
            f_priority.clone(): "p0",
            f_ticket.clone(): "TKT-FORM-001",
            f_note.clone(): "Submitted through T074 form"
        }
    });
    let (st, _, receipt1) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(valid_submit_body.clone()),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "first form submit must return 201: {receipt1}"
    );
    assert_eq!(receipt1["deduplicated"], false);
    assert_eq!(receipt1["table_uid"], tuid);
    assert_eq!(receipt1["view_uid"], form_vuid);
    assert_eq!(receipt1["submitted_by_uid"], ed_uid);
    let receipt_code = receipt1["receipt_code"].as_str().unwrap().to_owned();
    assert!(
        receipt_code.starts_with("NK-"),
        "unexpected receipt_code: {receipt_code}"
    );
    let form_rec_uid = receipt1["record_uid"].as_str().unwrap().to_owned();
    let expected_deep_link = format!("/projects/{puid}/tables/{tuid}/records/{form_rec_uid}");
    assert_eq!(receipt1["deep_link"], expected_deep_link);
    assert_eq!(
        total_record_count(&app, &puid, &tuid, &own_c, &own_csrf).await,
        count_before + 1
    );

    // Re-submit SAME idempotency_key "idem-001" -> 200 OK, SAME receipt & record_uid, ZERO new records!
    let (st, _, receipt2) = send_json(
        &app,
        "POST",
        &form_submit_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(valid_submit_body),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "duplicate form submit must return 200: {receipt2}"
    );
    assert_eq!(receipt2["deduplicated"], true);
    assert_eq!(receipt2["submission_uid"], receipt1["submission_uid"]);
    assert_eq!(receipt2["receipt_code"], receipt_code);
    assert_eq!(receipt2["record_uid"], form_rec_uid);
    assert_eq!(receipt2["deep_link"], expected_deep_link);
    assert_eq!(
        total_record_count(&app, &puid, &tuid, &own_c, &own_csrf).await,
        count_before + 1,
        "idempotent replay MUST NOT create duplicate records"
    );

    // 7. Cross-5-View Identity Check for `form_rec_uid`!
    // (1) Grid (`POST /records/query`)
    let (st, _, grid_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/query"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "grid query failed: {grid_res}");
    let grid_rec = grid_res["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_uid"] == form_rec_uid)
        .expect("form record must appear in Grid");
    assert_eq!(grid_rec["values"][&f_title], "Form Created Launch");
    assert_eq!(
        grid_rec["values"][&f_status], "in_progress",
        "form default_override must apply to status"
    );
    assert_eq!(grid_rec["values"][&f_due], "2026-07-15");
    assert_eq!(grid_rec["values"][&f_priority], "p0");
    assert_eq!(grid_rec["values"][&f_ticket], "TKT-FORM-001");
    assert_eq!(grid_rec["values"][&f_note], "Submitted through T074 form");
    assert!(
        !grid_rec["values"][&f_seq].is_null(),
        "auto_number must be allocated by prepare_record_values_in_tx"
    );

    // (2) Kanban (`POST /views/kanban/query`)
    let (st, _, kanban_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/views/kanban/query"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "group_by_field_uid": f_status })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "kanban query failed: {kanban_res}");
    let in_prog_col = kanban_res["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["key"] == "in_progress")
        .expect("in_progress kanban column");
    let kanban_card = in_prog_col["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["record_uid"] == form_rec_uid)
        .expect("form record must appear in Kanban in_progress column");
    assert_eq!(kanban_card["title"], "Form Created Launch");

    // (3) Calendar (`POST /views/calendar/query`)
    let (st, _, cal_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/views/calendar/query"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_due,
            "mode": "month",
            "range_start": "2026-07-01",
            "range_end": "2026-07-31"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "calendar query failed: {cal_res}");
    let cal_event = cal_res["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["record_uid"] == form_rec_uid)
        .expect("form record must appear in Calendar");
    assert_eq!(cal_event["title"], "Form Created Launch");
    assert_eq!(cal_event["start_date"], "2026-07-15");

    // (4) Gallery (`GET /views/gallery`)
    let (st, _, gal_after) = send_json(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={shared_gal_uid}"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "gallery query after form submit failed");
    let gal_card = find_card(&gal_after, &form_rec_uid);
    assert_eq!(gal_card["title"], "Form Created Launch");
    assert_eq!(gal_card["values"][&f_status], "in_progress");
    assert_eq!(gal_card["values"][&f_priority], "p0");

    // (5) Record Detail (`GET /records/{record_uid}` with `"form_submit"` history!)
    let (st, _, detail_res) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{form_rec_uid}"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "record detail failed: {detail_res}");
    assert_eq!(detail_res["record"]["record_uid"], form_rec_uid);
    assert_eq!(detail_res["deep_link"], expected_deep_link);
    assert_eq!(
        detail_res["record"]["values"][&f_title],
        "Form Created Launch"
    );
    let history = detail_res["history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["version"], 1);
    assert_eq!(history[0]["action"], "form_submit");

    // 8. T071 Common View Lifecycle Regression on BOTH `gallery` AND `form` views
    // Create personal gallery view (filtered to priority == "p0") & personal form view as editor
    let (st, _, personal_gal) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "name": "My P0 Gallery",
            "view_type": "gallery",
            "scope": "personal",
            "config": {
                "filter": {
                    "logic": "and",
                    "nodes": [
                        { "kind": "condition", "field_uid": f_priority, "operator": "eq", "value": "p0" }
                    ]
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create personal gallery failed: {personal_gal}"
    );
    let personal_gal_uid = personal_gal["view"]["view_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Editor queries own personal gallery -> sees ONLY P0 record (`form_rec_uid`)
    let (st, _, ed_pgal) = send_json(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={personal_gal_uid}"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ed_pgal["total_matched"], 1);
    assert_eq!(ed_pgal["cards"][0]["record_uid"], form_rec_uid);

    // Owner querying editor's personal gallery -> 404 isolation
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("{gallery_uri}?view_uid={personal_gal_uid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "personal gallery must be 404 for others"
    );

    let (st, _, personal_form) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "name": "My Quick Intake Form",
            "view_type": "form",
            "scope": "personal",
            "config": {
                "form": {
                    "title": "Personal Quick Form"
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create personal form failed: {personal_form}"
    );
    let personal_form_uid = personal_form["view"]["view_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Owner accessing editor's personal form schema or submit -> 404 isolation
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("{views_uri}/{personal_form_uid}/form"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "personal form schema must be 404 for others"
    );

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{personal_form_uid}/form/submit"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "idempotency_key": "idem-personal-iso",
            "values": { f_title.clone(): "Should Fail" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "personal form submit must be 404 for others"
    );

    // Rename, duplicate, favorite, set default, RBAC 403, and delete on BOTH shared gallery AND shared form views
    for (kind, shared_uid, new_name, copy_name) in [
        (
            "gallery",
            &shared_gal_uid,
            "Launch Media Gallery Renamed",
            "Launch Media Gallery Copy",
        ),
        (
            "form",
            &form_vuid,
            "Launch Intake Form Renamed",
            "Launch Intake Form Copy",
        ),
    ] {
        // Rename as owner
        let (st, _, renamed) = send_json(
            &app,
            "PATCH",
            &format!("{views_uri}/{shared_uid}"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "name": new_name })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "rename shared {kind} failed: {renamed}");
        assert_eq!(renamed["view"]["name"], new_name);
        assert_eq!(renamed["view"]["view_type"], kind);

        // Duplicate as owner
        let (st, _, dup) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{shared_uid}/duplicate"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "name": copy_name, "scope": "shared" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CREATED,
            "duplicate shared {kind} failed: {dup}"
        );
        let dup_uid = dup["view"]["view_uid"].as_str().unwrap().to_owned();
        assert_eq!(dup["view"]["view_type"], kind);
        assert_eq!(dup["view"]["name"], copy_name);

        // Favorite as owner
        let (st, _, fav) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{shared_uid}/favorite"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "is_favorite": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "favorite shared {kind} failed: {fav}");
        assert_eq!(fav["view"]["is_favorite"], true);

        // Set default as owner
        let (st, _, def) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{shared_uid}/default"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "shared_default": true })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "set default shared {kind} failed: {def}"
        );
        assert_eq!(def["view"]["is_default"], true);

        // Verify persistence via GET /views
        let (st, _, listed) = send_json(&app, "GET", &views_uri, Some(&own_c), None, None).await;
        assert_eq!(st, StatusCode::OK);
        let found = find_view(&listed, shared_uid).expect("shared view in list");
        assert_eq!(found["name"], new_name);
        assert_eq!(found["view_type"], kind);
        assert_eq!(found["is_favorite"], true);
        assert_eq!(found["is_default"], true);
        assert!(find_view(&listed, &dup_uid).is_some());

        // Unauthorized viewer & editor get 403 on shared view PATCH & DELETE
        for (role_label, cookie, csrf) in [("viewer", &vw_c, &vw_csrf), ("editor", &ed_c, &ed_csrf)]
        {
            let (st, _, upd_err) = send_json(
                &app,
                "PATCH",
                &format!("{views_uri}/{shared_uid}"),
                Some(cookie),
                Some(csrf),
                Some(json!({ "name": "Hijacked View" })),
            )
            .await;
            assert_eq!(
                st,
                StatusCode::FORBIDDEN,
                "{role_label} PATCH shared {kind} view must be 403: {upd_err}"
            );

            let (st, _, del_err) = send_json(
                &app,
                "DELETE",
                &format!("{views_uri}/{shared_uid}"),
                Some(cookie),
                Some(csrf),
                None,
            )
            .await;
            assert_eq!(
                st,
                StatusCode::FORBIDDEN,
                "{role_label} DELETE shared {kind} view must be 403: {del_err}"
            );
        }

        // Owner deletes duplicated shared view cleanly
        let (st, _, del_ok) = send_json(
            &app,
            "DELETE",
            &format!("{views_uri}/{dup_uid}"),
            Some(&own_c),
            Some(&own_csrf),
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "owner DELETE duplicated {kind} failed: {del_ok}"
        );
        assert_eq!(del_ok["deleted"], true);
    }
}
