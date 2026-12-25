//! T067 integration tests:
//! - Persistent record reorder (`POST .../records/reorder`) + stable `(position, id)` cursor pagination + RBAC
//! - Persistent field reorder (`POST .../fields/reorder`) + schema_version CAS + schema lease enforcement
//! - Per-user grid layout persistence (`GET/PUT .../grid-layout`) + 64 KiB validation + user isolation
//! - Security invariant: `hiddenFieldUids` in grid-layout NEVER bypasses sensitive-column redaction or mutates schema

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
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

async fn make_app() -> (axum::Router, Arc<AppServices>, TempDirGuard) {
    let tmp = TempDirGuard::new("t067");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t067"), false, None, None)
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

async fn login_user(app: &axum::Router, username: &str) -> (String, String) {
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
    (ck.unwrap(), body["csrf_token"].as_str().unwrap().to_owned())
}

async fn create_user(
    app: &axum::Router,
    admin_cookie: &str,
    admin_csrf: &str,
    username: &str,
) -> String {
    let (st, _, body) = send_json(
        app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(admin_cookie),
        Some(admin_csrf),
        Some(json!({ "username": username, "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create user {username} failed: {body}"
    );
    body["user_uid"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn t067_record_field_reorder_grid_layout_and_sensitive_boundary() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner, editor, viewer, and project
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t067",
            "team_name": "Nookrel T067 Team",
            "admin_username": "owner67",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (own_c, own_csrf) = login_user(&app, "owner67").await;
    let ed_uid = create_user(&app, &own_c, &own_csrf, "editor67").await;
    let vw_uid = create_user(&app, &own_c, &own_csrf, "viewer67").await;

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T067 Grid Layout & Reorder Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&ed_uid, "editor"), (&vw_uid, "viewer")] {
        let (st, _, resp) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_kind": "human", "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add {role} failed: {resp}");
    }

    let (ed_c, ed_csrf) = login_user(&app, "editor67").await;
    let (vw_c, vw_csrf) = login_user(&app, "viewer67").await;

    // 2. Create table with 4 columns (1 sensitive column restricted to admin/owner)
    let sensitive_cfg = json!({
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
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "员工与薪资台账",
            "fields": [
                { "name": "姓名", "field_type": "text", "is_primary": true },
                { "name": "部门", "field_type": "text" },
                { "name": "备注", "field_type": "text" },
                { "name": "薪资机密", "field_type": "text", "config": sensitive_cfg }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_name = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_dept = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_notes = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_secret = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let initial_schema_ver = tbl["table"]["schema_version"].as_i64().unwrap();
    assert_eq!(initial_schema_ver, 1);

    // 3. Seed 5 records (owner sets sensitive column on row 1)
    let secret_val = "TOP-SECRET-COMP-987654";
    let mut rec_uids = Vec::new();
    for i in 1..=5 {
        let mut vals = json!({
            f_name.clone(): format!("员工{i}"),
            f_dept.clone(): format!("研发{i}组"),
            f_notes.clone(): format!("常规备注-{i}")
        });
        if i == 1 {
            vals.as_object_mut()
                .unwrap()
                .insert(f_secret.clone(), json!(secret_val));
        }
        let (st, _, created) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create rec {i} failed: {created}");
        rec_uids.push(created["record"]["record_uid"].as_str().unwrap().to_owned());
    }
    let (r1, r2, r3, r4, r5) = (
        rec_uids[0].clone(),
        rec_uids[1].clone(),
        rec_uids[2].clone(),
        rec_uids[3].clone(),
        rec_uids[4].clone(),
    );

    // 4. Record Reorder: viewer MUST be rejected with 403
    let (st, _, vw_reorder) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/reorder"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "record_uids": [&r5, &r1, &r2, &r3, &r4] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer must not reorder records: {vw_reorder}"
    );

    // Stale expected_schema_version MUST be rejected with 409
    let (st, _, stale_rec_reorder) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/reorder"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uids": [&r5, &r2, &r4, &r1, &r3],
            "expected_schema_version": 999
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "stale schema version must fail: {stale_rec_reorder}"
    );
    assert_eq!(stale_rec_reorder["code"], "SCHEMA_VERSION_CONFLICT");

    // Editor reorders records -> 200 OK { reordered: 5 }
    let target_order = vec![r5.clone(), r2.clone(), r4.clone(), r1.clone(), r3.clone()];
    let (st, _, reorder_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/reorder"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uids": &target_order,
            "expected_schema_version": initial_schema_ver
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "record reorder failed: {reorder_resp}");
    assert_eq!(reorder_resp["reordered"], 5);

    // Subsequent GET /records returns exact persisted order and positions 0..4
    let (st, _, list_after) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let listed_rows = list_after["records"].as_array().unwrap();
    let listed_uids: Vec<String> = listed_rows
        .iter()
        .map(|r| r["record_uid"].as_str().unwrap().to_owned())
        .collect();
    let listed_positions: Vec<i64> = listed_rows
        .iter()
        .map(|r| r["position"].as_i64().unwrap())
        .collect();
    assert_eq!(listed_uids, target_order);
    assert_eq!(listed_positions, vec![0, 1, 2, 3, 4]);

    // Stable cursor pagination across reordered rows (limit=2 -> 3 pages, exact match)
    let mut paged_uids = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let url = match &cursor {
            Some(c) => format!("/api/v1/projects/{puid}/tables/{tuid}/records?limit=2&cursor={c}"),
            None => format!("/api/v1/projects/{puid}/tables/{tuid}/records?limit=2"),
        };
        let (st, _, page) = send_json(&app, "GET", &url, Some(&ed_c), None, None).await;
        assert_eq!(st, StatusCode::OK, "paged list failed: {page}");
        pages += 1;
        for row in page["records"].as_array().unwrap() {
            paged_uids.push(row["record_uid"].as_str().unwrap().to_owned());
        }
        if page["has_more"].as_bool().unwrap() {
            cursor = page["next_cursor"].as_str().map(str::to_owned);
            assert!(cursor.is_some());
        } else {
            assert!(page["next_cursor"].is_null());
            break;
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(paged_uids, target_order);

    // Partial reorder pushes unmentioned live records after mentioned ones in relative order
    let (st, _, partial_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/reorder"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "record_uids": [&r3, &r1] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "partial reorder failed: {partial_resp}");
    assert_eq!(partial_resp["reordered"], 5);

    let (st, _, list_partial) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let partial_uids: Vec<String> = list_partial["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["record_uid"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        partial_uids,
        vec![r3.clone(), r1.clone(), r5.clone(), r2.clone(), r4.clone()]
    );

    // 5. Field Reorder: schema lease lock (423), stale version (409), valid reorder bumps schema_version
    let (st, _, lease_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "ttl_ms": 60_000 })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "acquire schema lease failed: {lease_resp}"
    );
    let schema_lease_token = lease_resp["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    // Editor without lease token is rejected with 423 LOCKED
    let (st, _, locked_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/reorder"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "field_uids": [&f_dept, &f_name, &f_secret, &f_notes],
            "expected_schema_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::LOCKED,
        "expected 423 when schema lease held by owner: {locked_resp}"
    );

    // Stale expected_schema_version rejected with 409 CONFLICT
    let (st, _, stale_fld) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/reorder"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "field_uids": [&f_dept, &f_name, &f_secret, &f_notes],
            "expected_schema_version": 99,
            "schema_lease_token": &schema_lease_token
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "stale expected_schema_version must return 409: {stale_fld}"
    );
    assert_eq!(stale_fld["code"], "SCHEMA_VERSION_CONFLICT");

    // Owner reorders with valid lease token + matching expected_schema_version
    let new_field_order = vec![
        f_dept.clone(),
        f_name.clone(),
        f_secret.clone(),
        f_notes.clone(),
    ];
    let (st, _, fld_reorder_ok) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/reorder"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "field_uids": &new_field_order,
            "expected_schema_version": 1,
            "schema_lease_token": &schema_lease_token
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "valid field reorder failed: {fld_reorder_ok}"
    );
    assert_eq!(fld_reorder_ok["table"]["schema_version"], 2);
    assert_eq!(fld_reorder_ok["schema_version"], 2);
    let returned_order: Vec<String> = fld_reorder_ok["table"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["field_uid"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(returned_order, new_field_order);

    // Confirm GET /tables/{tuid} reflects persisted column order and bumped schema_version
    let (st, _, tbl_after_reorder) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tbl_after_reorder["table"]["schema_version"], 2);
    let persisted_order: Vec<String> = tbl_after_reorder["table"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["field_uid"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(persisted_order, new_field_order);

    // Release schema lease
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease/release"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "lease_token": &schema_lease_token })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Per-user Grid Layout Persistence (GET/PUT /grid-layout)
    // Initially null for both owner and viewer
    let (st, _, init_layout) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(init_layout["layout"].is_null());

    // Reject non-object layout payload (400)
    let (st, _, bad_type) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!(["not", "an", "object"])),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "non-object layout must fail: {bad_type}"
    );

    // Reject oversized layout > 64 KiB (400)
    let huge_str = "x".repeat(70 * 1024);
    let (st, _, too_big) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "layout": { "blob": huge_str } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "oversized layout >64KiB must fail: {too_big}"
    );

    // Owner saves full layout (wrapped in { layout: ... }) hiding non-sensitive column f_notes
    let owner_layout = json!({
        "widths": { f_name.clone(): 240, f_dept.clone(): 180 },
        "rowHeight": "tall",
        "frozenCount": 2,
        "hiddenFieldUids": [&f_notes],
        "hiddenRowUids": [&r4],
        "wrapText": true,
        "conditionalRules": [
            {
                "id": "rule_1",
                "fieldUid": &f_dept,
                "operator": "contains",
                "value": "研发",
                "tone": "info"
            }
        ],
        "summaryModes": { f_name.clone(): "count" }
    });
    let (st, _, own_put) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "layout": &owner_layout })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "owner PUT grid-layout failed: {own_put}"
    );
    assert_eq!(own_put["layout"], owner_layout);

    // Viewer saves a DIFFERENT layout (direct JSON object, with hiddenFieldUids: [])
    // Viewer has read access so PUT /grid-layout MUST succeed for their own preferences!
    let viewer_layout = json!({
        "widths": { f_name.clone(): 150 },
        "rowHeight": "compact",
        "frozenCount": 1,
        "hiddenFieldUids": [],
        "hiddenRowUids": [],
        "wrapText": false,
        "conditionalRules": [],
        "summaryModes": { f_dept.clone(): "filled" }
    });
    let (st, _, vw_put) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(viewer_layout.clone()),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "viewer PUT grid-layout failed: {vw_put}"
    );
    assert_eq!(vw_put["layout"], viewer_layout);

    // Per-user isolation: owner's layout is untouched, viewer's layout is untouched, editor's is still null
    let (st, _, own_get) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(own_get["layout"], owner_layout);

    let (st, _, vw_get) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vw_get["layout"], viewer_layout);

    let (st, _, ed_get) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/grid-layout"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(ed_get["layout"].is_null());

    // 7. Security Invariant: hidden column != authz
    // Even though viewer saved `hiddenFieldUids: []`, sensitive column MUST stay redacted/stripped!
    let (st, _, raw_vw_recs, vw_recs) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_vw_recs.contains(secret_val),
        "viewer GET /records MUST NEVER leak sensitive secret: {raw_vw_recs}"
    );
    let vw_r1 = vw_recs["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_uid"] == r1)
        .unwrap();
    assert_eq!(vw_r1["values"][&f_secret]["__redacted"], json!(true));

    // Also verify GET /records/channel-view (both view and export channels)
    let (st, _, raw_vw_cv_view, vw_cv_view) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/channel-view?channel=view"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_vw_cv_view.contains(secret_val),
        "viewer channel-view(view) MUST NEVER leak secret: {raw_vw_cv_view}"
    );
    let cv_r1 = vw_cv_view["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_uid"] == r1)
        .unwrap();
    assert_eq!(cv_r1["values"][&f_secret]["__redacted"], json!(true));

    let (st, _, raw_vw_cv_exp, vw_cv_exp) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/channel-view?channel=export"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_vw_cv_exp.contains(secret_val),
        "viewer channel-view(export) MUST completely omit secret: {raw_vw_cv_exp}"
    );
    let exp_r1 = vw_cv_exp["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_uid"] == r1)
        .unwrap();
    assert!(
        !exp_r1["values"]
            .as_object()
            .unwrap()
            .contains_key(&f_secret),
        "export channel must omit restricted sensitive column"
    );

    // Owner hiding f_notes in grid-layout MUST NOT mutate schema_version or hide f_notes from editor
    let (st, _, tbl_check) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tbl_check["table"]["schema_version"], 2);
    assert_eq!(tbl_check["table"]["fields"].as_array().unwrap().len(), 4);

    let (st, _, ed_recs) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ed_r1 = ed_recs["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_uid"] == r1)
        .unwrap();
    assert_eq!(ed_r1["values"][&f_notes], json!("常规备注-1"));
}
