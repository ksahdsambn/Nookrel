//! T072 integration tests: Kanban View (Status / Single-Select Grouping & Drag Write-Back)
//!
//! Covers the 2 T072 REST routes + T071 common view lifecycle regression on `kanban` views:
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/views/kanban/query`
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/views/kanban/move`
//!
//! Verifies:
//! 1. Grouping by `status` AND grouping by `single_select` (including `__uncategorized__`
//!    cards), default `{}` / empty body query, and `400` (`table.kanban.invalid_group_field`)
//!    when grouping by a non-`status`/`single_select` field.
//! 2. Moving 1 card (`todo` -> `doing`) updates ONLY that record's field value & `version`
//!    (all other records remain at `v1` with untouched values), syncs `GET /records` and
//!    typed indexes (`POST /records/query`), and records `"kanban_move"` in
//!    `tbl_record_history` (`GET .../records/{record_uid}`).
//! 3. Stale `expected_version` move rejected with `409` (`RECORD_VERSION_CONFLICT`);
//!    invalid option rejected with `400` (`table.kanban.invalid_option`);
//!    active record lease held by another user rejected with `423` (`ALREADY_LOCKED`);
//!    missing CSRF on `/views/kanban/move` rejected with `403`.
//! 4. `viewer` receives `can_drag: false` from `POST .../kanban/query` and `403` from
//!    `POST .../kanban/move`.
//! 5. Sensitive column protections:
//!    - Hidden sensitive column values never leak in `POST .../kanban/query` cards for `viewer`
//!      (or in `POST .../kanban/move` returned record for `editor`).
//!    - Grouping by a sensitive column without `view` access returns `403`.
//!    - Grouping by a sensitive column with `view` access but without `edit` access returns
//!      `can_drag: false` on query and `403` on move.
//!    - Sensitive primary field is stripped from `card.values` and redacted on `card.title`
//!      (falls back to `record_uid`) for unauthorized users.
//! 6. T071 common view lifecycle regression on `kanban` views: create shared & personal
//!    `kanban` views, query via `view_uid` (with personal view isolation `404`), rename,
//!    duplicate, favorite, set default, and verify unauthorized `viewer` & `editor` receive
//!    `403` on shared `kanban` view update/delete.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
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
    let tmp = TempDirGuard::new("t072");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t072"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Option<String>, Value) {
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
    let headers = resp.headers().clone();
    let set_cookie = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .next()
        .and_then(|s| s.split(';').next())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, set_cookie, val)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (st, _, ck, val) = send_raw(app, method, uri, cookie, csrf, body).await;
    (st, ck, val)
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

fn find_column<'a>(board: &'a Value, key: &str) -> &'a Value {
    board["columns"]
        .as_array()
        .expect("columns array")
        .iter()
        .find(|c| c["key"].as_str() == Some(key))
        .unwrap_or_else(|| panic!("column `{key}` not found in board: {board}"))
}

fn card_uids(col: &Value) -> Vec<&str> {
    col["cards"]
        .as_array()
        .expect("cards array")
        .iter()
        .map(|c| c["record_uid"].as_str().unwrap())
        .collect()
}

fn find_view<'a>(views_payload: &'a Value, view_uid: &str) -> Option<&'a Value> {
    views_payload["views"]
        .as_array()
        .expect("views array")
        .iter()
        .find(|v| v["view_uid"].as_str() == Some(view_uid))
}

#[tokio::test]
async fn t072_kanban_query_move_rbac_sensitive_and_t071_lifecycle() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor + viewer
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t072",
            "team_name": "Nookrel T072 Team",
            "admin_username": "owner72",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf, _owner_uid) = login_user(&app, "owner72").await;

    let mut created_uids = Vec::new();
    for uname in ["editor72", "viewer72"] {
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
    let (ed_uid, viewer_uid) = (created_uids[0].clone(), created_uids[1].clone());

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T072 Kanban Project" })),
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

    let (ed_c, ed_csrf, _) = login_user(&app, "editor72").await;
    let (vw_c, vw_csrf, _) = login_user(&app, "viewer72").await;

    // 2. Create main Kanban table with:
    //    - Title (text, primary)
    //    - Status (status, indexed)
    //    - Priority (single_select)
    //    - Secret Note (text, sensitive: admin-only view)
    //    - Secret Stage (status, sensitive: admin-only view)
    //    - Locked Stage (single_select, sensitive: editor can view, only team_owner can edit)
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T072 Sprint Board",
            "fields": [
                { "name": "Title", "field_type": "text", "is_primary": true, "is_required": true },
                {
                    "name": "Status",
                    "field_type": "status",
                    "is_indexed": true,
                    "config": {
                        "options": [
                            { "id": "todo", "label": "To Do", "color": "#64748b" },
                            { "id": "doing", "label": "Doing", "color": "#2563eb" },
                            { "id": "done", "label": "Done", "color": "#16a34a" }
                        ]
                    }
                },
                {
                    "name": "Priority",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "id": "p0", "label": "Urgent", "color": "#dc2626" },
                            { "id": "p1", "label": "Normal", "color": "#f59e0b" }
                        ]
                    }
                },
                { "name": "Secret Note", "field_type": "text" },
                {
                    "name": "Secret Stage",
                    "field_type": "status",
                    "config": {
                        "options": [
                            { "id": "draft", "label": "Draft", "color": "#94a3b8" },
                            { "id": "approved", "label": "Approved", "color": "#10b981" }
                        ]
                    }
                },
                {
                    "name": "Locked Stage",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "id": "open", "label": "Open", "color": "#3b82f6" },
                            { "id": "closed", "label": "Closed", "color": "#22c55e" }
                        ]
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_status = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_priority = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_secret_note = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_secret_stage = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_locked_stage = fields[5]["field_uid"].as_str().unwrap().to_owned();

    // Configure sensitive policies
    let admin_only_policy = json!({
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
    let (st, _, resp) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_secret_note}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": admin_only_policy })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "set admin_only policy failed: {resp}");
    let editor_view_only_policy = json!({
        "options": [
            { "id": "open", "label": "Open", "color": "#3b82f6" },
            { "id": "closed", "label": "Closed", "color": "#22c55e" }
        ],
        "sensitive_policy": {
            "enabled": true,
            "classification": "restricted",
            "allow_view_roles": ["editor", "project_admin", "team_owner"],
            "allow_edit_roles": ["team_owner"],
            "allow_export_roles": ["team_owner"],
            "allow_outbound": false,
            "allow_model": false,
            "allow_agent": false
        }
    });
    let (st, _, resp) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_locked_stage}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": editor_view_only_policy })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "set editor_view_only policy failed: {resp}"
    );

    // Restrict Secret Stage to admin-only while preserving its select options
    let (st, _, resp) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_secret_stage}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "config": {
                "options": [
                    { "id": "draft", "label": "Draft", "color": "#94a3b8" },
                    { "id": "approved", "label": "Approved", "color": "#10b981" }
                ],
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
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "update secret stage policy failed: {resp}"
    );

    // Seed 3 records:
    // r1: status="todo", priority="p0", secret_note="TOP-SECRET-ALPHA"
    // r2: status="todo", priority=null (uncategorized on priority), secret_note="TOP-SECRET-BETA"
    // r3: status=null (uncategorized on status), priority="p1", secret_note="TOP-SECRET-GAMMA"
    let mut r_uids = Vec::new();
    for vals in [
        json!({
            &f_title: "Card Alpha",
            &f_status: "todo",
            &f_priority: "p0",
            &f_secret_note: "TOP-SECRET-ALPHA",
            &f_secret_stage: "draft",
            &f_locked_stage: "open"
        }),
        json!({
            &f_title: "Card Beta",
            &f_status: "todo",
            &f_secret_note: "TOP-SECRET-BETA",
            &f_secret_stage: "approved",
            &f_locked_stage: "open"
        }),
        json!({
            &f_title: "Card Gamma",
            &f_priority: "p1",
            &f_secret_note: "TOP-SECRET-GAMMA",
            &f_locked_stage: "closed"
        }),
    ] {
        let (st, _, rec) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "seed record failed: {rec}");
        assert_eq!(rec["record"]["version"], 1);
        r_uids.push(rec["record"]["record_uid"].as_str().unwrap().to_owned());
    }
    let (r1, r2, r3) = (&r_uids[0], &r_uids[1], &r_uids[2]);

    let kanban_query_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views/kanban/query");
    let kanban_move_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views/kanban/move");

    // 3. Query Kanban grouped by `status` (default `{}` auto-selects first status/single_select)
    let (st, _, board_default) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "kanban default query failed: {board_default}"
    );
    assert_eq!(board_default["table_uid"], tuid);
    assert_eq!(board_default["group_by_field_uid"], f_status);
    assert_eq!(board_default["can_drag"], true);
    assert_eq!(
        card_uids(find_column(&board_default, "todo")),
        vec![r1.as_str(), r2.as_str()]
    );
    assert_eq!(find_column(&board_default, "todo")["count"], 2);
    assert_eq!(find_column(&board_default, "doing")["count"], 0);
    assert_eq!(find_column(&board_default, "done")["count"], 0);
    assert_eq!(
        card_uids(find_column(&board_default, "__uncategorized__")),
        vec![r3.as_str()]
    );

    // Also verify completely empty body works on kanban/query (with valid CSRF)
    let (st, _, board_empty_body) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "kanban empty-body query failed: {board_empty_body}"
    );
    assert_eq!(board_empty_body["group_by_field_uid"], f_status);

    // 4. Query Kanban grouped by `single_select` (`Priority`) including uncategorized card r2
    let (st, _, board_prio) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "group_by_field_uid": f_priority })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "kanban single_select query failed: {board_prio}"
    );
    assert_eq!(board_prio["group_by_field_uid"], f_priority);
    assert_eq!(board_prio["can_drag"], true);
    assert_eq!(card_uids(find_column(&board_prio, "p0")), vec![r1.as_str()]);
    assert_eq!(card_uids(find_column(&board_prio, "p1")), vec![r3.as_str()]);
    assert_eq!(
        card_uids(find_column(&board_prio, "__uncategorized__")),
        vec![r2.as_str()]
    );

    // 5. Reject grouping by non-status/single_select field (`Title` text) with 400
    let (st, _, bad_group) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "group_by_field_uid": f_title })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 for text group field: {bad_group}"
    );
    assert_eq!(bad_group["message_id"], "table.kanban.invalid_group_field");

    // 6. Move 1 card (`r1`: `todo` -> `doing`) as editor:
    //    - Missing CSRF -> 403
    let (st, _, no_csrf) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        None,
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "doing",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "expected CSRF 403 on kanban move: {no_csrf}"
    );

    //    - Valid move by editor
    let (st, _, move_resp) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "doing",
            "target_position": 42,
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "kanban move failed: {move_resp}");
    assert_eq!(move_resp["record"]["record_uid"], *r1);
    assert_eq!(move_resp["record"]["version"], 2);
    assert_eq!(move_resp["record"]["position"], 42);
    assert_eq!(move_resp["record"]["values"][&f_status], "doing");
    assert_eq!(move_resp["record"]["values"][&f_priority], "p0");
    // Sensitive column must NOT leak in move response returned to editor!
    assert!(
        move_resp["record"]["values"].get(&f_secret_note).is_none(),
        "sensitive column leaked in move_kanban_card response: {move_resp}"
    );

    // Verify ONLY r1 changed in `GET /records`, while r2 and r3 stay at version 1 untouched
    let (st, _, grid_list) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "GET /records failed: {grid_list}");
    let recs = grid_list["records"].as_array().unwrap();
    let rec_by_uid = |uid: &str| {
        recs.iter()
            .find(|x| x["record_uid"].as_str() == Some(uid))
            .unwrap()
    };
    assert_eq!(rec_by_uid(r1)["version"], 2);
    assert_eq!(rec_by_uid(r1)["values"][&f_status], "doing");
    assert_eq!(rec_by_uid(r1)["values"][&f_secret_note], "TOP-SECRET-ALPHA");
    assert_eq!(rec_by_uid(r2)["version"], 1);
    assert_eq!(rec_by_uid(r2)["values"][&f_status], "todo");
    assert_eq!(rec_by_uid(r3)["version"], 1);
    assert!(rec_by_uid(r3)["values"].get(&f_status).is_none());

    // Verify `POST /records/query` (indexed status filter) reflects `doing` for r1
    let (st, _, q_doing) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/query"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [
                    { "kind": "condition", "field_uid": f_status, "operator": "eq", "value": "doing" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "query doing failed: {q_doing}");
    assert_eq!(q_doing["total_matched"], 1);
    assert_eq!(q_doing["records"][0]["record_uid"], *r1);

    // Verify `"kanban_move"` recorded in `tbl_record_history` via `GET .../records/{r1}`
    let (st, _, detail) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r1}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "GET record detail failed: {detail}");
    let history = detail["history"].as_array().unwrap();
    let kanban_hist = history
        .iter()
        .find(|h| h["action"].as_str() == Some("kanban_move"))
        .unwrap_or_else(|| panic!("expected kanban_move history entry, got: {history:?}"));
    assert_eq!(kanban_hist["version"], 2);
    assert_eq!(kanban_hist["before_values"][&f_status], "todo");
    assert_eq!(kanban_hist["after_values"][&f_status], "doing");

    // 7. Error handling on move:
    //    - Stale `expected_version` (v1 when current is v2) -> 409 RECORD_VERSION_CONFLICT
    let (st, _, stale_res) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "done",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "expected 409 stale version: {stale_res}"
    );
    assert_eq!(stale_res["code"], "RECORD_VERSION_CONFLICT");
    assert_eq!(stale_res["current_version"], 2);

    //    - Invalid option ID -> 400 table.kanban.invalid_option
    let (st, _, bad_opt) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "nonexistent_stage",
            "expected_version": 2
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 invalid option: {bad_opt}"
    );
    assert_eq!(bad_opt["message_id"], "table.kanban.invalid_option");

    //    - Active record lease held by owner blocks editor move with 423 ALREADY_LOCKED
    let (st, _, lease_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r1}/lease"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "ttl_ms": 60_000 })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "acquire record lease failed: {lease_res}"
    );
    let lease_token = lease_res["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, locked_res) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "done",
            "expected_version": 2
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::LOCKED,
        "expected 423 locked move: {locked_res}"
    );
    assert_eq!(locked_res["code"], "ALREADY_LOCKED");

    //    - Lease holder WITH valid lease_token succeeds (r1 -> done, v3)
    let (st, _, leased_move) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "done",
            "expected_version": 2,
            "lease_token": lease_token
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "move with valid lease_token failed: {leased_move}"
    );
    assert_eq!(leased_move["record"]["version"], 3);
    assert_eq!(leased_move["record"]["values"][&f_status], "done");

    // Release lease
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r1}/lease/release"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "lease_token": lease_token })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    //    - Moving card to `__uncategorized__` clears status value (r1 v3 -> v4)
    let (st, _, clear_move) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r1,
            "group_by_field_uid": f_status,
            "target_option": "__uncategorized__",
            "expected_version": 3
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "move to uncategorized failed: {clear_move}"
    );
    assert_eq!(clear_move["record"]["version"], 4);
    assert!(clear_move["record"]["values"].get(&f_status).is_none());

    // 8. Viewer RBAC & Sensitive column enforcement:
    //    - Viewer query on normal Status column: can_drag == false, Secret Note stripped from ALL cards
    let (st, _, vw_board) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "group_by_field_uid": f_status })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "viewer kanban query failed: {vw_board}");
    assert_eq!(vw_board["can_drag"], false);
    let serialized_vw_board = vw_board.to_string();
    assert!(
        !serialized_vw_board.contains("TOP-SECRET"),
        "sensitive column leaked to viewer in kanban query: {serialized_vw_board}"
    );
    for col in vw_board["columns"].as_array().unwrap() {
        for card in col["cards"].as_array().unwrap() {
            assert!(card["values"].get(&f_secret_note).is_none());
            assert!(card["values"].get(&f_secret_stage).is_none());
            assert!(card["values"].get(&f_locked_stage).is_none());
        }
    }

    //    - Viewer attempting POST .../kanban/move -> 403
    let (st, _, vw_move) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "record_uid": r2,
            "group_by_field_uid": f_status,
            "target_option": "doing",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer move should be 403: {vw_move}"
    );

    //    - Sensitive group_by_field WITHOUT view access -> 403 (both viewer and editor)
    for (label, cookie, csrf) in [("viewer", &vw_c, &vw_csrf), ("editor", &ed_c, &ed_csrf)] {
        let (st, _, denied) = send_json(
            &app,
            "POST",
            &kanban_query_uri,
            Some(cookie),
            Some(csrf),
            Some(json!({ "group_by_field_uid": f_secret_stage })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} querying hidden sensitive group field should be 403: {denied}"
        );
        assert_eq!(denied["message_id"], "tables.sensitive.forbidden");
    }

    //    - Sensitive group_by_field WITH view access for editor, WITHOUT edit access ->
    //      can_drag == false on query AND 403 on move!
    let (st, _, ed_locked_board) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "group_by_field_uid": f_locked_stage })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "editor view-only sensitive group query failed: {ed_locked_board}"
    );
    assert_eq!(ed_locked_board["can_drag"], false);
    assert_eq!(find_column(&ed_locked_board, "open")["count"], 2);
    assert_eq!(find_column(&ed_locked_board, "closed")["count"], 1);

    let (st, _, ed_locked_move) = send_json(
        &app,
        "POST",
        &kanban_move_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r2,
            "group_by_field_uid": f_locked_stage,
            "target_option": "closed",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor moving card on edit-restricted sensitive column must be 403: {ed_locked_move}"
    );

    // 9. Sensitive primary field redaction on card.title & card.values
    let (st, _, secret_tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T072 Sensitive Primary Table",
            "fields": [
                { "name": "Classified Codename", "field_type": "text", "is_primary": true, "is_required": true },
                {
                    "name": "Stage",
                    "field_type": "status",
                    "config": {
                        "options": [
                            { "id": "active", "label": "Active", "color": "#2563eb" },
                            { "id": "done", "label": "Done", "color": "#16a34a" }
                        ]
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create secret_tbl failed: {secret_tbl}"
    );
    let s_tuid = secret_tbl["table"]["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let s_fields = secret_tbl["table"]["fields"].as_array().unwrap();
    let sf_primary = s_fields[0]["field_uid"].as_str().unwrap().to_owned();
    let sf_stage = s_fields[1]["field_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/fields/{sf_primary}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": admin_only_policy })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, s_rec) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                &sf_primary: "OPERATION-NIGHTFALL",
                &sf_stage: "active"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s_ruid = s_rec["record"]["record_uid"].as_str().unwrap().to_owned();

    // Owner sees actual primary title
    let (st, _, own_s_board) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/views/kanban/query"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        find_column(&own_s_board, "active")["cards"][0]["title"],
        "OPERATION-NIGHTFALL"
    );

    // Viewer gets redacted title (record_uid) and primary field stripped from values
    let (st, _, vw_s_board) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/views/kanban/query"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !vw_s_board.to_string().contains("OPERATION-NIGHTFALL"),
        "sensitive primary title leaked to viewer: {vw_s_board}"
    );
    let vw_card = &find_column(&vw_s_board, "active")["cards"][0];
    assert_eq!(vw_card["title"], s_ruid);
    assert!(vw_card["values"].get(&sf_primary).is_none());

    // 10. T071 Common View Lifecycle Regression on `kanban` Views
    let views_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views");

    // Create a shared kanban view (as owner, allow_editor_update: false)
    let (st, _, shared_kb) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "Team Sprint Kanban",
            "view_type": "kanban",
            "scope": "shared",
            "allow_editor_update": false,
            "config": {
                "kanban": {
                    "group_by_field_uid": f_status,
                    "summary_field_uids": [&f_priority],
                    "hide_empty_columns": false
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create shared kanban view failed: {shared_kb}"
    );
    let shared_kb_uid = shared_kb["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(shared_kb["view"]["view_type"], "kanban");
    assert_eq!(shared_kb["view"]["scope"], "shared");

    // Create a personal kanban view (as editor, grouped by Priority + filtered to p0)
    let (st, _, personal_kb) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "name": "My Priority Board",
            "view_type": "kanban",
            "scope": "personal",
            "config": {
                "kanban": {
                    "group_by_field_uid": f_priority
                },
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
        "create personal kanban view failed: {personal_kb}"
    );
    let personal_kb_uid = personal_kb["view"]["view_uid"].as_str().unwrap().to_owned();

    // Query Kanban using editor's personal view_uid -> uses saved group_by_field_uid & filter
    let (st, _, personal_board) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "view_uid": personal_kb_uid })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "query personal kanban view failed: {personal_board}"
    );
    assert_eq!(personal_board["view_uid"], personal_kb_uid);
    assert_eq!(personal_board["group_by_field_uid"], f_priority);
    assert_eq!(
        card_uids(find_column(&personal_board, "p0")),
        vec![r1.as_str()]
    );
    assert_eq!(find_column(&personal_board, "p1")["count"], 0);

    // Owner/viewer querying editor's personal kanban view_uid -> 404 isolation
    let (st, _, iso_err) = send_json(
        &app,
        "POST",
        &kanban_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "view_uid": personal_kb_uid })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "personal kanban view leaked across users: {iso_err}"
    );

    // Rename shared kanban view (as owner)
    let (st, _, renamed) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{shared_kb_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "Team Delivery Kanban" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename shared kanban failed: {renamed}");
    assert_eq!(renamed["view"]["name"], "Team Delivery Kanban");
    assert_eq!(renamed["view"]["view_type"], "kanban");

    // Duplicate shared kanban view (as owner)
    let (st, _, dup) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{shared_kb_uid}/duplicate"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "Team Delivery Kanban Copy", "scope": "shared" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "duplicate shared kanban failed: {dup}"
    );
    let dup_kb_uid = dup["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(dup["view"]["view_type"], "kanban");
    assert_eq!(dup["view"]["name"], "Team Delivery Kanban Copy");

    // Favorite & set default on shared kanban view (as owner)
    let (st, _, fav) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{shared_kb_uid}/favorite"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "is_favorite": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "favorite kanban failed: {fav}");
    assert_eq!(fav["view"]["is_favorite"], true);

    let (st, _, def) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{shared_kb_uid}/default"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "shared_default": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "set default kanban failed: {def}");
    assert_eq!(def["view"]["is_default"], true);

    // Verify persistence via GET /views
    let (st, _, listed) = send_json(&app, "GET", &views_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let found_shared = find_view(&listed, &shared_kb_uid).expect("shared kanban view in list");
    assert_eq!(found_shared["name"], "Team Delivery Kanban");
    assert_eq!(found_shared["view_type"], "kanban");
    assert_eq!(found_shared["is_favorite"], true);
    assert_eq!(found_shared["is_default"], true);
    assert!(find_view(&listed, &dup_kb_uid).is_some());

    // Unauthorized viewer & editor get 403 on shared kanban view PATCH & DELETE
    for (label, cookie, csrf) in [("viewer", &vw_c, &vw_csrf), ("editor", &ed_c, &ed_csrf)] {
        let (st, _, upd_err) = send_json(
            &app,
            "PATCH",
            &format!("{views_uri}/{shared_kb_uid}"),
            Some(cookie),
            Some(csrf),
            Some(json!({ "name": "Hijacked Kanban" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} updating shared kanban view must be 403: {upd_err}"
        );

        let (st, _, del_err) = send_json(
            &app,
            "DELETE",
            &format!("{views_uri}/{shared_kb_uid}"),
            Some(cookie),
            Some(csrf),
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} deleting shared kanban view must be 403: {del_err}"
        );
    }

    // Owner CAN delete duplicated shared kanban view cleanly
    let (st, _, del_ok) = send_json(
        &app,
        "DELETE",
        &format!("{views_uri}/{dup_kb_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "owner delete duplicated kanban failed: {del_ok}"
    );
    assert_eq!(del_ok["deleted"], true);
}
