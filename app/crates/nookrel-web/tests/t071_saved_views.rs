//! T071 integration tests: Saved Views (Personal & Shared Views)
//!
//! Covers all 7 REST routes:
//! - `GET    /api/v1/projects/{project_uid}/tables/{table_uid}/views`
//! - `POST   /api/v1/projects/{project_uid}/tables/{table_uid}/views`
//! - `PATCH  /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}`
//! - `DELETE /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}`
//! - `POST   /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/duplicate`
//! - `POST   /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/default`
//! - `POST   /api/v1/projects/{project_uid}/tables/{table_uid}/views/{view_uid}/favorite`
//!
//! Verifies:
//! 1. Personal view isolation: Member A and Member B create distinct personal views with
//!    different filters; each only sees shared views + their own personal views; Member A
//!    updating their personal filter/sort does not affect Member B; Member B (and even
//!    admin) attempting to PATCH, DELETE, duplicate, default, favorite, or query Member A's
//!    personal `view_uid` fails with `404` (`table.view.not_found`).
//! 2. Shared view lifecycle: Admin/Owner creates a `shared` view (`allow_editor_update: false`),
//!    renames it, duplicates it (both empty `{}` and explicit name), sets it as shared default,
//!    toggles favorite (both empty `{}` toggle and explicit boolean) — all persist cleanly
//!    across subsequent `GET /views` without favorite wiping out `is_default`.
//! 3. Shared view authorization: Unauthorized `viewer` AND unauthorized `editor` (when
//!    `allow_editor_update: false`) attempting to create a `shared` view, duplicate into
//!    `shared` scope, PATCH/rename a `shared` view, DELETE a `shared` view, or set a
//!    `shared` view as shared table default are ALL rejected with `403`.
//! 4. Authorized `editor` when `allow_editor_update: true` CAN update that shared view
//!    (while still blocked from changing `allow_editor_update` and while `viewer` stays `403`).
//! 5. Per-user favorites and per-user defaults (`tbl_view_user_prefs`): Member A favoriting
//!    a shared view or setting a personal default does NOT affect Member B, and deleting a
//!    personal default falls back cleanly to the shared default.
//! 6. Validation errors (`table.view.invalid_type`, `table.view.invalid_scope`) and CSRF
//!    enforcement on mutating endpoints.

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
    let tmp = TempDirGuard::new("t071");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t071"), false, None, None)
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

fn find_view<'a>(views_payload: &'a Value, view_uid: &str) -> Option<&'a Value> {
    views_payload["views"]
        .as_array()
        .expect("views array")
        .iter()
        .find(|v| v["view_uid"].as_str() == Some(view_uid))
}

#[tokio::test]
async fn t071_saved_views_isolation_rbac_defaults_and_favorites() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor A + editor B + viewer
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t071",
            "team_name": "Nookrel T071 Team",
            "admin_username": "owner71",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf, owner_uid) = login_user(&app, "owner71").await;

    let mut created_uids = Vec::new();
    for uname in ["editor_a71", "editor_b71", "viewer71"] {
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
    let (ed_a_uid, ed_b_uid, viewer_uid) = (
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
        Some(json!({ "name": "T071 Saved Views Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [
        (&ed_a_uid, "editor"),
        (&ed_b_uid, "editor"),
        (&viewer_uid, "viewer"),
    ] {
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

    let (ed_a_c, ed_a_csrf, _) = login_user(&app, "editor_a71").await;
    let (ed_b_c, ed_b_csrf, _) = login_user(&app, "editor_b71").await;
    let (vw_c, vw_csrf, _) = login_user(&app, "viewer71").await;

    // 2. Create table + seed records across three statuses
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T071 Issues Table",
            "fields": [
                { "name": "Title", "field_type": "text", "is_primary": true, "is_required": true },
                {
                    "name": "Status",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "id": "todo", "label": "To Do", "color": "#64748b" },
                            { "id": "doing", "label": "Doing", "color": "#2563eb" },
                            { "id": "done", "label": "Done", "color": "#16a34a" }
                        ]
                    }
                },
                { "name": "Priority", "field_type": "integer" }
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

    let records_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/records");
    let query_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/records/query");
    let views_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views");

    for (title, status, prio) in [
        ("Item Todo 1", "todo", 1),
        ("Item Todo 2", "todo", 2),
        ("Item Doing 1", "doing", 3),
        ("Item Done 1", "done", 4),
    ] {
        let (st, _, r) = send_json(
            &app,
            "POST",
            &records_uri,
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({
                "values": {
                    f_title.clone(): title,
                    f_status.clone(): status,
                    f_priority.clone(): prio
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "seed record failed: {r}");
    }

    // 3. CSRF & Validation checks
    let (st, _, _) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_a_c),
        None, // missing CSRF!
        Some(json!({ "name": "No CSRF View", "view_type": "grid", "scope": "personal" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "missing CSRF must be rejected");

    let (st, _, err_body) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "name": "Bad Type", "view_type": "timeline", "scope": "personal" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "invalid type failed: {err_body}"
    );
    assert_eq!(
        err_body["message_id"].as_str(),
        Some("table.view.invalid_type")
    );

    let (st, _, err_body) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "name": "Bad Scope", "view_type": "grid", "scope": "team" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "invalid scope failed: {err_body}"
    );
    assert_eq!(
        err_body["message_id"].as_str(),
        Some("table.view.invalid_scope")
    );

    // 4. Personal view isolation: Member A (editor_a) and Member B (viewer) create distinct personal views
    let filter_eq = |status_val: &str| {
        json!({
            "logic": "and",
            "nodes": [
                {
                    "kind": "condition",
                    "field_uid": f_status.clone(),
                    "operator": "eq",
                    "value": status_val
                }
            ]
        })
    };

    let (st, _, va_resp) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({
            "name": "Alice Todo Focus",
            "view_type": "grid",
            "scope": "personal",
            "config": {
                "filter": filter_eq("todo"),
                "sorts": [{ "field_uid": f_priority.clone(), "direction": "desc" }]
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "editor A personal view failed: {va_resp}"
    );
    let va_uid = va_resp["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(va_resp["view"]["scope"].as_str(), Some("personal"));
    assert_eq!(
        va_resp["view"]["owner_uid"].as_str(),
        Some(ed_a_uid.as_str())
    );
    assert_eq!(va_resp["view"]["can_edit"].as_bool(), Some(true));

    // Viewer can also create & manage their OWN personal view!
    let (st, _, vb_resp) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "name": "Viewer Doing Watchlist",
            "view_type": "grid",
            "scope": "personal",
            "config": {
                "filter": filter_eq("doing")
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "viewer personal view failed: {vb_resp}"
    );
    let vb_uid = vb_resp["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(
        vb_resp["view"]["owner_uid"].as_str(),
        Some(viewer_uid.as_str())
    );
    assert_eq!(vb_resp["view"]["can_edit"].as_bool(), Some(true));

    // Editor A lists views -> sees ONLY va_uid (not vb_uid)
    let (st, _, list_a) = send_json(&app, "GET", &views_uri, Some(&ed_a_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(find_view(&list_a, &va_uid).is_some());
    assert!(
        find_view(&list_a, &vb_uid).is_none(),
        "Member A must never see Member B's personal view: {list_a}"
    );

    // Viewer lists views -> sees ONLY vb_uid (not va_uid)
    let (st, _, list_vw) = send_json(&app, "GET", &views_uri, Some(&vw_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(find_view(&list_vw, &vb_uid).is_some());
    assert!(
        find_view(&list_vw, &va_uid).is_none(),
        "Member B must never see Member A's personal view: {list_vw}"
    );

    // Query records using personal views: A gets 2 'todo' rows, Viewer gets 1 'doing' row
    let (st, _, qa) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "view_uid": va_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "query va failed: {qa}");
    assert_eq!(qa["total_matched"].as_u64(), Some(2));

    let (st, _, qb) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "view_uid": vb_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "query vb failed: {qb}");
    assert_eq!(qb["total_matched"].as_u64(), Some(1));

    // Member A modifies their personal view filter to "done" -> Member B's view & query are unaffected
    let (st, _, upd_a) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{va_uid}"),
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({
            "name": "Alice Done Focus",
            "config": {
                "filter": filter_eq("done"),
                "groups": [{ "field_uid": f_status.clone(), "direction": "asc" }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch va failed: {upd_a}");
    assert_eq!(upd_a["view"]["name"].as_str(), Some("Alice Done Focus"));

    let (st, _, qa2) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "view_uid": va_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(qa2["total_matched"].as_u64(), Some(1));
    assert_eq!(
        qa2["records"][0]["values"][&f_title].as_str(),
        Some("Item Done 1")
    );

    let (st, _, qb2) = send_json(
        &app,
        "POST",
        &query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "view_uid": vb_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(qb2["total_matched"].as_u64(), Some(1));
    assert_eq!(
        qb2["records"][0]["values"][&f_title].as_str(),
        Some("Item Doing 1")
    );

    // Member B (editor_b & viewer) AND even Owner attempting to access/mutate Member A's personal view -> 404!
    for (label, ck, csrf) in [
        ("editor_b", ed_b_c.as_str(), ed_b_csrf.as_str()),
        ("viewer", vw_c.as_str(), vw_csrf.as_str()),
        ("owner", own_c.as_str(), own_csrf.as_str()),
    ] {
        let (st, _, r) = send_json(
            &app,
            "POST",
            &query_uri,
            Some(ck),
            Some(csrf),
            Some(json!({ "view_uid": va_uid })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} querying another member's personal view must be 404: {r}"
        );
        assert_eq!(r["message_id"].as_str(), Some("table.view.not_found"));

        let (st, _, r) = send_json(
            &app,
            "PATCH",
            &format!("{views_uri}/{va_uid}"),
            Some(ck),
            Some(csrf),
            Some(json!({ "name": "Hijacked" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} patching another member's personal view must be 404: {r}"
        );

        let (st, _, r) = send_json(
            &app,
            "DELETE",
            &format!("{views_uri}/{va_uid}"),
            Some(ck),
            Some(csrf),
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} deleting another member's personal view must be 404: {r}"
        );

        let (st, _, r) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{va_uid}/duplicate"),
            Some(ck),
            Some(csrf),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} duplicating another member's personal view must be 404: {r}"
        );

        let (st, _, r) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{va_uid}/favorite"),
            Some(ck),
            Some(csrf),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} favoriting another member's personal view must be 404: {r}"
        );

        let (st, _, r) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{va_uid}/default"),
            Some(ck),
            Some(csrf),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "{label} defaulting another member's personal view must be 404: {r}"
        );
    }

    // 5. Admin/Owner creates a SHARED view (allow_editor_update: false), renames, duplicates, sets default, toggles favorite
    let (st, _, sh_resp) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "Team Shared Grid",
            "view_type": "grid",
            "scope": "shared",
            "allow_editor_update": false,
            "config": {
                "filter": filter_eq("todo"),
                "frozen_columns": 1,
                "row_height": "compact",
                "wrap_text": true
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create shared view failed: {sh_resp}"
    );
    let sh_uid = sh_resp["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(sh_resp["view"]["scope"].as_str(), Some("shared"));
    assert_eq!(
        sh_resp["view"]["owner_uid"].as_str(),
        Some(owner_uid.as_str())
    );
    assert_eq!(
        sh_resp["view"]["allow_editor_update"].as_bool(),
        Some(false)
    );
    assert_eq!(sh_resp["view"]["can_edit"].as_bool(), Some(true));

    // Rename shared view
    let (st, _, sh_ren) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{sh_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "Team Active Backlog" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename shared view failed: {sh_ren}");
    assert_eq!(sh_ren["view"]["name"].as_str(), Some("Team Active Backlog"));

    // Duplicate shared view with empty `{}` (auto-names with " (Copy)")
    let (st, _, sh_dup) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/duplicate"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "duplicate shared view failed: {sh_dup}"
    );
    let sh_dup_uid = sh_dup["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_ne!(sh_dup_uid, sh_uid);
    assert_eq!(
        sh_dup["view"]["name"].as_str(),
        Some("Team Active Backlog (Copy)")
    );
    assert_eq!(sh_dup["view"]["scope"].as_str(), Some("shared"));
    assert_eq!(sh_dup["view"]["config"]["frozen_columns"].as_i64(), Some(1));

    // Set shared view as shared table default
    let (st, _, sh_def) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/default"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "set default shared view failed: {sh_def}"
    );
    assert_eq!(sh_def["view"]["is_default"].as_bool(), Some(true));

    // Owner toggles favorite with empty `{}` -> true, then `{}` -> false, then explicit true -> true
    let (st, _, fav1) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/favorite"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "toggle fav 1 failed: {fav1}");
    assert_eq!(fav1["view"]["is_favorite"].as_bool(), Some(true));
    assert_eq!(
        fav1["view"]["is_default"].as_bool(),
        Some(true),
        "favoriting the default shared view must NOT clear is_default"
    );

    let (st, _, fav2) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/favorite"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(fav2["view"]["is_favorite"].as_bool(), Some(false));
    assert_eq!(fav2["view"]["is_default"].as_bool(), Some(true));

    let (st, _, fav3) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/favorite"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "is_favorite": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(fav3["view"]["is_favorite"].as_bool(), Some(true));
    assert_eq!(fav3["view"]["is_default"].as_bool(), Some(true));

    // Verify persistence across subsequent GET /views
    let (st, _, list_own) = send_json(&app, "GET", &views_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let sh_listed = find_view(&list_own, &sh_uid).expect("shared view listed");
    assert_eq!(sh_listed["name"].as_str(), Some("Team Active Backlog"));
    assert_eq!(sh_listed["is_default"].as_bool(), Some(true));
    assert_eq!(sh_listed["is_favorite"].as_bool(), Some(true));
    assert!(find_view(&list_own, &sh_dup_uid).is_some());

    // 6. Unauthorized `viewer` AND unauthorized `editor` (allow_editor_update == false) rejected with 403!
    for (role_label, ck, csrf) in [
        ("viewer", vw_c.as_str(), vw_csrf.as_str()),
        ("editor", ed_a_c.as_str(), ed_a_csrf.as_str()),
    ] {
        // Create shared view -> 403
        let (st, _, r) = send_json(
            &app,
            "POST",
            &views_uri,
            Some(ck),
            Some(csrf),
            Some(json!({ "name": "Unauth Shared", "view_type": "grid", "scope": "shared" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{role_label} creating shared view must be 403: {r}"
        );
        assert_eq!(
            r["message_id"].as_str(),
            Some("table.view.shared_forbidden")
        );

        // Duplicate into shared scope -> 403
        let (st, _, r) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{sh_uid}/duplicate"),
            Some(ck),
            Some(csrf),
            Some(json!({ "name": "Forced Shared Copy", "scope": "shared" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{role_label} duplicating into shared scope must be 403: {r}"
        );
        assert_eq!(
            r["message_id"].as_str(),
            Some("table.view.shared_forbidden")
        );

        // PATCH/rename shared view -> 403
        let (st, _, r) = send_json(
            &app,
            "PATCH",
            &format!("{views_uri}/{sh_uid}"),
            Some(ck),
            Some(csrf),
            Some(json!({ "name": "Tampered Name" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{role_label} patching shared view must be 403: {r}"
        );
        assert_eq!(r["message_id"].as_str(), Some("table.view.edit_forbidden"));

        // DELETE shared view -> 403
        let (st, _, r) = send_json(
            &app,
            "DELETE",
            &format!("{views_uri}/{sh_uid}"),
            Some(ck),
            Some(csrf),
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{role_label} deleting shared view must be 403: {r}"
        );
        assert_eq!(r["message_id"].as_str(), Some("table.view.edit_forbidden"));

        // Set shared view as shared default -> 403
        let (st, _, r) = send_json(
            &app,
            "POST",
            &format!("{views_uri}/{sh_uid}/default"),
            Some(ck),
            Some(csrf),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{role_label} setting shared default must be 403: {r}"
        );
        assert_eq!(
            r["message_id"].as_str(),
            Some("table.view.shared_forbidden")
        );
    }

    // Viewer duplicating a shared view with empty `{}` cleanly forks it into a PERSONAL view!
    let (st, _, vw_fork) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/duplicate"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "viewer fork shared view failed: {vw_fork}"
    );
    assert_eq!(vw_fork["view"]["scope"].as_str(), Some("personal"));
    assert_eq!(
        vw_fork["view"]["owner_uid"].as_str(),
        Some(viewer_uid.as_str())
    );
    let vw_fork_uid = vw_fork["view"]["view_uid"].as_str().unwrap().to_owned();

    // Viewer can rename & delete their own personal forked view
    let (st, _, vw_ren) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{vw_fork_uid}"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "name": "Viewer Fork Renamed" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "viewer rename own personal view failed: {vw_ren}"
    );

    let (st, _, vw_del) = send_json(
        &app,
        "DELETE",
        &format!("{views_uri}/{vw_fork_uid}"),
        Some(&vw_c),
        Some(&vw_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "viewer delete own personal view failed: {vw_del}"
    );
    assert_eq!(vw_del["deleted"].as_bool(), Some(true));

    // 7. Authorized `editor` when `allow_editor_update: true` CAN update that shared view
    let (st, _, sh_enable) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{sh_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "allow_editor_update": true })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "enable allow_editor_update failed: {sh_enable}"
    );
    assert_eq!(
        sh_enable["view"]["allow_editor_update"].as_bool(),
        Some(true)
    );
    // Owner's favorite and default flags must still be preserved after PATCH!
    assert_eq!(sh_enable["view"]["is_favorite"].as_bool(), Some(true));
    assert_eq!(sh_enable["view"]["is_default"].as_bool(), Some(true));

    // Editor A now sees can_edit == true and CAN update the shared view
    let (st, _, list_a_sh) = send_json(&app, "GET", &views_uri, Some(&ed_a_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        find_view(&list_a_sh, &sh_uid).unwrap()["can_edit"].as_bool(),
        Some(true)
    );

    let (st, _, ed_upd) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{sh_uid}"),
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "name": "Team Backlog (Editor Refined)" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "authorized editor PATCH shared view failed: {ed_upd}"
    );
    assert_eq!(
        ed_upd["view"]["name"].as_str(),
        Some("Team Backlog (Editor Refined)")
    );

    // Editor STILL cannot toggle allow_editor_update on the shared view -> 403
    let (st, _, ed_toggle_err) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{sh_uid}"),
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "allow_editor_update": false })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor changing allow_editor_update must be 403: {ed_toggle_err}"
    );
    assert_eq!(
        ed_toggle_err["message_id"].as_str(),
        Some("table.view.shared_forbidden")
    );

    // Viewer is STILL rejected with 403 even when allow_editor_update == true!
    let (st, _, vw_upd_err) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{sh_uid}"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "name": "Viewer Should Fail" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer PATCH shared view must still be 403: {vw_upd_err}"
    );

    // 8. Per-user favorites & per-user defaults (`tbl_view_user_prefs`)
    // Editor A favorites shared view `sh_uid`; Editor B & Viewer must still see is_favorite == false
    let (st, _, fav_a) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{sh_uid}/favorite"),
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({ "is_favorite": true })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "editor A favorite shared view failed: {fav_a}"
    );
    assert_eq!(fav_a["view"]["is_favorite"].as_bool(), Some(true));
    assert_eq!(fav_a["view"]["is_default"].as_bool(), Some(true));

    let (st, _, list_b_fav) = send_json(&app, "GET", &views_uri, Some(&ed_b_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let sh_for_b = find_view(&list_b_fav, &sh_uid).unwrap();
    assert_eq!(
        sh_for_b["is_favorite"].as_bool(),
        Some(false),
        "Member A favoriting shared view must NOT affect Member B"
    );
    assert_eq!(sh_for_b["is_default"].as_bool(), Some(true));

    // Editor A sets their personal view `va_uid` as their personal default ->
    // Only `va_uid` is default for Editor A (`sh_uid` becomes is_default: false for A),
    // while Editor B still sees `sh_uid` as is_default: true!
    let (st, _, def_a) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{va_uid}/default"),
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "editor A set personal default failed: {def_a}"
    );
    assert_eq!(def_a["view"]["is_default"].as_bool(), Some(true));

    let (st, _, list_a_def) = send_json(&app, "GET", &views_uri, Some(&ed_a_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        find_view(&list_a_def, &va_uid).unwrap()["is_default"].as_bool(),
        Some(true)
    );
    assert_eq!(
        find_view(&list_a_def, &sh_uid).unwrap()["is_default"].as_bool(),
        Some(false),
        "personal default override should leave exactly one default view for Member A"
    );
    assert_eq!(
        find_view(&list_a_def, &sh_uid).unwrap()["is_favorite"].as_bool(),
        Some(true),
        "personal default override must not clear Member A's favorite on shared view"
    );

    let (st, _, list_b_def) = send_json(&app, "GET", &views_uri, Some(&ed_b_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        find_view(&list_b_def, &sh_uid).unwrap()["is_default"].as_bool(),
        Some(true),
        "Member A's personal default must NOT affect Member B"
    );

    // When Editor A deletes their personal default `va_uid`, Editor A cleanly falls back to shared default `sh_uid`
    let (st, _, del_a) = send_json(
        &app,
        "DELETE",
        &format!("{views_uri}/{va_uid}"),
        Some(&ed_a_c),
        Some(&ed_a_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete va failed: {del_a}");
    assert_eq!(del_a["deleted"].as_bool(), Some(true));

    let (st, _, list_a_fallback) =
        send_json(&app, "GET", &views_uri, Some(&ed_a_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(find_view(&list_a_fallback, &va_uid).is_none());
    assert_eq!(
        find_view(&list_a_fallback, &sh_uid).unwrap()["is_default"].as_bool(),
        Some(true),
        "deleting personal default must fall back cleanly to shared default"
    );
}
