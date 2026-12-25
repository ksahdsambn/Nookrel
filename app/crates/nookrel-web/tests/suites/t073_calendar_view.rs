//! T073 integration tests: Calendar View (Single Date / Date Range, Month/Week, Unscheduled & Reschedule)
//!
//! Covers the 2 T073 REST routes + T071 common view lifecycle regression on `calendar` views:
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/views/calendar/query`
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/views/calendar/reschedule`
//!
//! Verifies:
//! 1. Single `date` field mode, `(start_date, end_date)` range mode, and `datetime` field mode
//!    across `"month"` and `"week"` queries (including default `{}` & empty body, exact
//!    `range_start`/`range_end` `YYYY-MM-DD`, overlapping multi-day events, and
//!    `unscheduled_records` for records missing `start_field_uid`).
//! 2. Validation errors mapped cleanly (`table.calendar.invalid_date_field`,
//!    `table.calendar.invalid_mode`, `table.calendar.invalid_date`,
//!    `table.calendar.end_before_start`, `table.calendar.no_date_field`).
//! 3. Scheduling an unscheduled record onto a day, then rescheduling its `(start_date, end_date)`
//!    range -> exact canonical `YYYY-MM-DD` (zero timezone drift) in `GET /records`,
//!    typed index updated (`POST /records/query`), `"calendar_reschedule"` logged in
//!    `tbl_record_history` (`GET .../records/{record_uid}`), and ONLY target record's version
//!    bumped while all other records remain untouched.
//! 4. Rejecting `end_date < start_date` AND rejecting `start_date > existing end_date` (when
//!    `end_date` is omitted) with `400` (`table.calendar.end_before_start`) and ZERO writes.
//! 5. Stale `expected_version` -> `409` (`RECORD_VERSION_CONFLICT`), active record lease ->
//!    `423` (`ALREADY_LOCKED`) & succeeds with valid `lease_token`, missing CSRF -> `403`.
//! 6. RBAC & sensitive field enforcement:
//!    - `viewer` receives `can_reschedule: false` and `403` on reschedule.
//!    - Hidden sensitive fields stripped from `events[*].values`, `unscheduled_records[*].values`,
//!      and `reschedule` returned `record.values`.
//!    - Hidden sensitive `start_field_uid` / `end_field_uid` -> `403` (`tables.sensitive.forbidden`).
//!    - View-only sensitive `start_field_uid` / `end_field_uid` -> `can_reschedule: false` and
//!      `403` on reschedule.
//!    - Sensitive primary field stripped from `values` and redacted on `title` (falls back to
//!      `record_uid`) for both `events` and `unscheduled_records`.
//! 7. T071 common view lifecycle regression on `calendar` views: create shared & personal
//!    `calendar` views, query via `view_uid` (with personal view isolation `404`), rename,
//!    duplicate, favorite, set default, and verify unauthorized `viewer` & `editor` receive
//!    `403` on shared `calendar` view `PATCH` & `DELETE`.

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
    let tmp = TempDirGuard::new("t073");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t073"), false, None, None)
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

fn event_uids(payload: &Value) -> Vec<&str> {
    payload["events"]
        .as_array()
        .expect("events array")
        .iter()
        .map(|e| e["record_uid"].as_str().unwrap())
        .collect()
}

fn unscheduled_uids(payload: &Value) -> Vec<&str> {
    payload["unscheduled_records"]
        .as_array()
        .expect("unscheduled_records array")
        .iter()
        .map(|e| e["record_uid"].as_str().unwrap())
        .collect()
}

fn find_event<'a>(payload: &'a Value, record_uid: &str) -> &'a Value {
    payload["events"]
        .as_array()
        .expect("events array")
        .iter()
        .find(|e| e["record_uid"].as_str() == Some(record_uid))
        .unwrap_or_else(|| panic!("event `{record_uid}` not found in payload: {payload}"))
}

fn find_view<'a>(views_payload: &'a Value, view_uid: &str) -> Option<&'a Value> {
    views_payload["views"]
        .as_array()
        .expect("views array")
        .iter()
        .find(|v| v["view_uid"].as_str() == Some(view_uid))
}

#[tokio::test]
async fn t073_calendar_query_reschedule_rbac_sensitive_and_t071_lifecycle() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor + viewer
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t073",
            "team_name": "Nookrel T073 Team",
            "admin_username": "owner73",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf, _owner_uid) = login_user(&app, "owner73").await;

    let mut created_uids = Vec::new();
    for uname in ["editor73", "viewer73"] {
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
        Some(json!({ "name": "T073 Calendar Project" })),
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

    let (ed_c, ed_csrf, _) = login_user(&app, "editor73").await;
    let (vw_c, vw_csrf, _) = login_user(&app, "viewer73").await;

    // 2. Create main Calendar table:
    //    - Title (text, primary)
    //    - Start Date (date, indexed)
    //    - End Date (date, indexed)
    //    - Due Date (date)
    //    - Scheduled At (datetime)
    //    - Category (single_select)
    //    - Secret Note (text, sensitive: admin-only view)
    //    - Secret Date (date, sensitive: admin-only view)
    //    - Locked Deadline (date, sensitive: editor can view, only team_owner can edit)
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T073 Release Schedule",
            "fields": [
                { "name": "Title", "field_type": "text", "is_primary": true, "is_required": true },
                { "name": "Start Date", "field_type": "date", "is_indexed": true },
                { "name": "End Date", "field_type": "date", "is_indexed": true },
                { "name": "Due Date", "field_type": "date" },
                { "name": "Scheduled At", "field_type": "datetime" },
                {
                    "name": "Category",
                    "field_type": "single_select",
                    "config": {
                        "options": [
                            { "id": "launch", "label": "Launch", "color": "#2563eb" },
                            { "id": "ops", "label": "Ops", "color": "#16a34a" }
                        ]
                    }
                },
                { "name": "Secret Note", "field_type": "text" },
                { "name": "Secret Date", "field_type": "date" },
                { "name": "Locked Deadline", "field_type": "date" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_start = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_end = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_due = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_dt = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_cat = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_secret_note = fields[6]["field_uid"].as_str().unwrap().to_owned();
    let f_secret_date = fields[7]["field_uid"].as_str().unwrap().to_owned();
    let f_locked_date = fields[8]["field_uid"].as_str().unwrap().to_owned();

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
    for fuid in [&f_secret_note, &f_secret_date] {
        let (st, _, resp) = send_json(
            &app,
            "PATCH",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{fuid}"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "config": admin_only_policy })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "set admin_only policy failed: {resp}");
    }

    let editor_view_only_policy = json!({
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
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_locked_date}"),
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

    // Seed 5 records for deterministic June 2026 testing:
    // r1: Launch Kickoff — Start 2026-06-05 .. End 2026-06-09 (overlaps week 2026-06-08..2026-06-14!), Due 2026-06-09, DT 2026-06-05T09:00:00Z
    // r2: Single-day Event — Start 2026-06-10 (no End), Due 2026-06-10, DT 2026-06-10T14:30:00Z
    // r3: Unscheduled Draft — no Start, no End, no Due, no DT
    // r4: July Milestone — Start 2026-07-05 .. End 2026-07-10 (outside June!)
    // r5: Cross-Week Freeze — Start 2026-06-06 .. End 2026-06-18 (spans ENTIRE week 2026-06-08..2026-06-14!)
    let mut r_uids = Vec::new();
    for vals in [
        json!({
            &f_title: "Launch Kickoff",
            &f_start: "2026-06-05",
            &f_end: "2026-06-09",
            &f_due: "2026-06-09",
            &f_dt: "2026-06-05T09:00:00Z",
            &f_cat: "launch",
            &f_secret_note: "SECRET-LAUNCH-1",
            &f_secret_date: "2026-06-05",
            &f_locked_date: "2026-06-12"
        }),
        json!({
            &f_title: "Design Review",
            &f_start: "2026-06-10",
            &f_due: "2026-06-10",
            &f_dt: "2026-06-10T14:30:00Z",
            &f_cat: "ops",
            &f_secret_note: "SECRET-OPS-2",
            &f_locked_date: "2026-06-15"
        }),
        json!({
            &f_title: "Unscheduled Backlog Item",
            &f_cat: "launch",
            &f_secret_note: "SECRET-UNSCHED-3"
        }),
        json!({
            &f_title: "July Milestone",
            &f_start: "2026-07-05",
            &f_end: "2026-07-10",
            &f_due: "2026-07-10",
            &f_cat: "launch",
            &f_secret_note: "SECRET-JULY-4"
        }),
        json!({
            &f_title: "Cross-Week Freeze",
            &f_start: "2026-06-06",
            &f_end: "2026-06-18",
            &f_cat: "ops",
            &f_secret_note: "SECRET-FREEZE-5"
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
    let (r1, r2, r3, r4, r5) = (&r_uids[0], &r_uids[1], &r_uids[2], &r_uids[3], &r_uids[4]);

    let cal_query_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views/calendar/query");
    let cal_reschedule_uri =
        format!("/api/v1/projects/{puid}/tables/{tuid}/views/calendar/reschedule");

    // 3. Default `{}` and completely empty-body queries succeed
    let (st, _, cal_default) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "default calendar query failed: {cal_default}"
    );
    assert_eq!(cal_default["table_uid"], tuid);
    assert_eq!(cal_default["start_field_uid"], f_start);
    assert_eq!(cal_default["mode"], "month");
    assert_eq!(cal_default["can_reschedule"], true);
    assert_eq!(cal_default["range_start"].as_str().unwrap().len(), 10);
    assert_eq!(cal_default["range_end"].as_str().unwrap().len(), 10);
    assert_eq!(unscheduled_uids(&cal_default), vec![r3.as_str()]);

    let (st, _, cal_empty_body) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "empty-body calendar query failed: {cal_empty_body}"
    );
    assert_eq!(cal_empty_body["start_field_uid"], f_start);

    // 4. Single `date` field mode (`Due Date`) across `month` and `week`
    let (st, _, single_month) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_due,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "single-date month query failed: {single_month}"
    );
    assert_eq!(single_month["start_field_uid"], f_due);
    assert!(single_month["end_field_uid"].is_null());
    assert_eq!(single_month["mode"], "month");
    assert_eq!(single_month["range_start"], "2026-06-01");
    assert_eq!(single_month["range_end"], "2026-06-30");
    assert_eq!(single_month["can_reschedule"], true);
    assert_eq!(event_uids(&single_month), vec![r1.as_str(), r2.as_str()]);
    assert_eq!(find_event(&single_month, r1)["start_date"], "2026-06-09");
    assert_eq!(find_event(&single_month, r1)["end_date"], "2026-06-09");
    assert_eq!(find_event(&single_month, r1)["is_range"], false);
    // r3 and r5 both lack Due Date -> both in unscheduled_records
    assert_eq!(
        unscheduled_uids(&single_month),
        vec![r3.as_str(), r5.as_str()]
    );

    // Single-date `week` query anchored by single `range_start` (2026-06-10 is Wed -> Mon 08..Sun 14)
    let (st, _, single_week) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_due,
            "mode": "week",
            "range_start": "2026-06-10"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "single-date week query failed: {single_week}"
    );
    assert_eq!(single_week["mode"], "week");
    assert_eq!(single_week["range_start"], "2026-06-08");
    assert_eq!(single_week["range_end"], "2026-06-14");
    assert_eq!(event_uids(&single_week), vec![r1.as_str(), r2.as_str()]);

    // Single `datetime` field mode (`Scheduled At`) in month mode
    let (st, _, dt_month) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_dt,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "datetime month query failed: {dt_month}"
    );
    assert_eq!(event_uids(&dt_month), vec![r1.as_str(), r2.as_str()]);
    assert_eq!(
        find_event(&dt_month, r1)["start_date"],
        "2026-06-05T09:00:00Z"
    );

    // 5. Range mode `(Start Date, End Date)` across `month` and `week` (verifying overlap boundaries!)
    let (st, _, range_month) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "range month query failed: {range_month}"
    );
    assert_eq!(range_month["start_field_uid"], f_start);
    assert_eq!(range_month["end_field_uid"], f_end);
    assert_eq!(range_month["range_start"], "2026-06-01");
    assert_eq!(range_month["range_end"], "2026-06-30");
    // Events sorted by start_date: r1 (06-05..06-09), r5 (06-06..06-18), r2 (06-10); r4 is in July!
    assert_eq!(
        event_uids(&range_month),
        vec![r1.as_str(), r5.as_str(), r2.as_str()]
    );
    assert_eq!(find_event(&range_month, r1)["is_range"], true);
    assert_eq!(find_event(&range_month, r1)["start_date"], "2026-06-05");
    assert_eq!(find_event(&range_month, r1)["end_date"], "2026-06-09");
    assert_eq!(find_event(&range_month, r2)["is_range"], false);
    assert_eq!(find_event(&range_month, r2)["start_date"], "2026-06-10");
    assert_eq!(find_event(&range_month, r2)["end_date"], "2026-06-10");
    assert_eq!(unscheduled_uids(&range_month), vec![r3.as_str()]);

    // Range `week` query for 2026-06-08..2026-06-14:
    // r1 (06-05..06-09) overlaps start boundary, r5 (06-06..06-18) spans entire week, r2 (06-10) is inside!
    let (st, _, range_week) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "mode": "week",
            "range_start": "2026-06-08",
            "range_end": "2026-06-14"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "range week query failed: {range_week}");
    assert_eq!(range_week["range_start"], "2026-06-08");
    assert_eq!(range_week["range_end"], "2026-06-14");
    assert_eq!(
        event_uids(&range_week),
        vec![r1.as_str(), r5.as_str(), r2.as_str()]
    );
    assert_eq!(unscheduled_uids(&range_week), vec![r3.as_str()]);

    // Query validation errors
    let (st, _, bad_field) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "start_field_uid": f_title })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 non-date field: {bad_field}"
    );
    assert_eq!(bad_field["message_id"], "table.calendar.invalid_date_field");

    let (st, _, bad_mode) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "mode": "quarter" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 invalid mode: {bad_mode}"
    );
    assert_eq!(bad_mode["message_id"], "table.calendar.invalid_mode");

    let (st, _, bad_q_range) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "range_start": "2026-06-20", "range_end": "2026-06-10" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 inverted range: {bad_q_range}"
    );
    assert_eq!(bad_q_range["message_id"], "table.calendar.end_before_start");

    // 6. Schedule unscheduled record r3 onto a day (`2026-06-11`), then reschedule its range (`2026-06-12..2026-06-16`)
    //    - Missing CSRF -> 403
    let (st, _, no_csrf) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        None,
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "start_date": "2026-06-11",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "expected CSRF 403 on reschedule: {no_csrf}"
    );

    //    - Schedule r3 onto 2026-06-11 (v1 -> v2) as editor
    let (st, _, sched_resp) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "start_date": "2026-06-11",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "schedule unscheduled record failed: {sched_resp}"
    );
    assert_eq!(sched_resp["record"]["record_uid"], *r3);
    assert_eq!(sched_resp["record"]["version"], 2);
    assert_eq!(sched_resp["record"]["values"][&f_start], "2026-06-11");
    // Hidden sensitive field MUST be stripped from returned RecordItem.values!
    assert!(
        sched_resp["record"]["values"].get(&f_secret_note).is_none(),
        "sensitive column leaked in reschedule response: {sched_resp}"
    );
    assert!(
        sched_resp["record"]["values"].get(&f_secret_date).is_none(),
        "sensitive date leaked in reschedule response: {sched_resp}"
    );

    //    - Verify r3 disappeared from unscheduled_records and appeared in June events
    let (st, _, after_sched) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(unscheduled_uids(&after_sched).is_empty());
    assert_eq!(find_event(&after_sched, r3)["start_date"], "2026-06-11");
    assert_eq!(find_event(&after_sched, r3)["is_range"], false);

    //    - Reschedule r3's (start_date, end_date) range (passing an offset timestamp for pure `date`
    //      field to confirm canonical `YYYY-MM-DD` storage with zero timezone drift!) (v2 -> v3)
    let (st, _, range_resched) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "start_date": "2026-06-12T23:30:00+08:00",
            "end_date": "2026-06-16",
            "expected_version": 2
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "range reschedule failed: {range_resched}"
    );
    assert_eq!(range_resched["record"]["version"], 3);
    assert_eq!(range_resched["record"]["values"][&f_start], "2026-06-12");
    assert_eq!(range_resched["record"]["values"][&f_end], "2026-06-16");
    assert!(
        range_resched["record"]["values"]
            .get(&f_secret_note)
            .is_none()
    );

    //    - Verify exact canonical `YYYY-MM-DD` in `GET /records` and ALL OTHER records untouched at v1!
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
    assert_eq!(rec_by_uid(r3)["version"], 3);
    assert_eq!(rec_by_uid(r3)["values"][&f_start], "2026-06-12");
    assert_eq!(rec_by_uid(r3)["values"][&f_end], "2026-06-16");
    assert_eq!(rec_by_uid(r3)["values"][&f_secret_note], "SECRET-UNSCHED-3");
    for untouched in [r1, r2, r4, r5] {
        assert_eq!(
            rec_by_uid(untouched)["version"],
            1,
            "unrelated record {untouched} version must remain 1"
        );
    }
    assert_eq!(rec_by_uid(r1)["values"][&f_start], "2026-06-05");
    assert_eq!(rec_by_uid(r1)["values"][&f_end], "2026-06-09");

    //    - Verify `tbl_typed_indexes` updated via `POST /records/query` filtering on indexed Start Date
    let (st, _, q_idx) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/query"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "filter": {
                "logic": "and",
                "nodes": [
                    { "kind": "condition", "field_uid": f_start, "operator": "eq", "value": "2026-06-12" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "indexed query failed: {q_idx}");
    assert_eq!(q_idx["total_matched"], 1);
    assert_eq!(q_idx["records"][0]["record_uid"], *r3);

    //    - Verify `"calendar_reschedule"` recorded in `tbl_record_history` via `GET .../records/{r3}`
    let (st, _, detail) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r3}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "GET record detail failed: {detail}");
    let history = detail["history"].as_array().unwrap();
    let cal_hist_entries: Vec<&Value> = history
        .iter()
        .filter(|h| h["action"].as_str() == Some("calendar_reschedule"))
        .collect();
    assert_eq!(
        cal_hist_entries.len(),
        2,
        "expected 2 calendar_reschedule history entries, got: {history:?}"
    );
    let latest_hist = cal_hist_entries
        .iter()
        .find(|h| h["version"] == 3)
        .expect("v3 calendar_reschedule entry");
    assert_eq!(latest_hist["before_values"][&f_start], "2026-06-11");
    assert_eq!(latest_hist["after_values"][&f_start], "2026-06-12");
    assert_eq!(latest_hist["after_values"][&f_end], "2026-06-16");

    // 7. Strict `end_date < start_date` rejection -> 400 (`table.calendar.end_before_start`) + ZERO writes!
    let (st, _, inv_err) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "start_date": "2026-06-20",
            "end_date": "2026-06-15",
            "expected_version": 3
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 for end_date < start_date: {inv_err}"
    );
    assert_eq!(inv_err["message_id"], "table.calendar.end_before_start");

    // Also reject rescheduling `start_date` to AFTER record's ALREADY-STORED `end_date` (2026-06-16)
    // WITHOUT supplying `end_date` -> 400 (`table.calendar.end_before_start`) + ZERO writes!
    let (st, _, inv_existing_err) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "start_date": "2026-06-19",
            "expected_version": 3
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "expected 400 for start_date > existing end_date: {inv_existing_err}"
    );
    assert_eq!(
        inv_existing_err["message_id"],
        "table.calendar.end_before_start"
    );

    // Invalid date format -> 400 (`table.calendar.invalid_date`) + ZERO writes
    for bad_date in ["2026-02-30", "not-a-date", "2026-06-15xyz"] {
        let (st, _, bad_dt_err) = send_json(
            &app,
            "POST",
            &cal_reschedule_uri,
            Some(&ed_c),
            Some(&ed_csrf),
            Some(json!({
                "record_uid": r3,
                "start_field_uid": f_start,
                "start_date": bad_date,
                "expected_version": 3
            })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "expected 400 for invalid date `{bad_date}`: {bad_dt_err}"
        );
        assert_eq!(bad_dt_err["message_id"], "table.calendar.invalid_date");
    }

    // Confirm ZERO writes occurred on r3 (still v3, still 2026-06-12..2026-06-16)
    let (st, _, r3_check) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r3}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r3_check["record"]["version"], 3);
    assert_eq!(r3_check["record"]["values"][&f_start], "2026-06-12");
    assert_eq!(r3_check["record"]["values"][&f_end], "2026-06-16");

    // 8. Stale `expected_version` -> 409; Active lease -> 423; Valid lease_token -> 200
    let (st, _, stale_res) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "start_date": "2026-06-13",
            "end_date": "2026-06-16",
            "expected_version": 2
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "expected 409 stale version: {stale_res}"
    );
    assert_eq!(stale_res["code"], "RECORD_VERSION_CONFLICT");
    assert_eq!(stale_res["current_version"], 3);

    // Owner acquires record lease on r3 -> editor reschedule blocked with 423
    let (st, _, lease_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r3}/lease"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "ttl_ms": 60_000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "acquire lease failed: {lease_res}");
    let lease_token = lease_res["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, locked_res) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "start_date": "2026-06-13",
            "end_date": "2026-06-16",
            "expected_version": 3
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::LOCKED,
        "expected 423 locked reschedule: {locked_res}"
    );
    assert_eq!(locked_res["code"], "ALREADY_LOCKED");

    // Lease holder WITH valid lease_token succeeds (v3 -> v4)
    let (st, _, leased_ok) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "record_uid": r3,
            "start_field_uid": f_start,
            "end_field_uid": f_end,
            "start_date": "2026-06-13",
            "end_date": "2026-06-17",
            "expected_version": 3,
            "lease_token": lease_token
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "leased reschedule failed: {leased_ok}");
    assert_eq!(leased_ok["record"]["version"], 4);
    assert_eq!(leased_ok["record"]["values"][&f_start], "2026-06-13");
    assert_eq!(leased_ok["record"]["values"][&f_end], "2026-06-17");

    // Release lease
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{r3}/lease/release"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "lease_token": lease_token })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 9. Viewer RBAC & Sensitive column enforcement:
    //    - Viewer query: can_reschedule == false, sensitive columns stripped from ALL events & unscheduled_records
    let (st, _, vw_cal) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "start_field_uid": f_due,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "viewer calendar query failed: {vw_cal}");
    assert_eq!(vw_cal["can_reschedule"], false);
    let vw_str = vw_cal.to_string();
    assert!(
        !vw_str.contains("SECRET-"),
        "sensitive field leaked to viewer in calendar query: {vw_str}"
    );
    for ev in vw_cal["events"].as_array().unwrap() {
        assert!(ev["values"].get(&f_secret_note).is_none());
        assert!(ev["values"].get(&f_secret_date).is_none());
        assert!(ev["values"].get(&f_locked_date).is_none());
    }
    for un in vw_cal["unscheduled_records"].as_array().unwrap() {
        assert!(un["values"].get(&f_secret_note).is_none());
        assert!(un["values"].get(&f_secret_date).is_none());
        assert!(un["values"].get(&f_locked_date).is_none());
    }

    //    - Viewer attempting POST .../calendar/reschedule -> 403
    let (st, _, vw_resched) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "record_uid": r1,
            "start_field_uid": f_start,
            "start_date": "2026-06-06",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer reschedule must be 403: {vw_resched}"
    );

    //    - Querying hidden sensitive start_field_uid OR end_field_uid -> 403
    for (label, cookie, csrf) in [("viewer", &vw_c, &vw_csrf), ("editor", &ed_c, &ed_csrf)] {
        let (st, _, denied_start) = send_json(
            &app,
            "POST",
            &cal_query_uri,
            Some(cookie),
            Some(csrf),
            Some(json!({ "start_field_uid": f_secret_date })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} querying hidden sensitive start field must be 403: {denied_start}"
        );
        assert_eq!(denied_start["message_id"], "tables.sensitive.forbidden");

        let (st, _, denied_end) = send_json(
            &app,
            "POST",
            &cal_query_uri,
            Some(cookie),
            Some(csrf),
            Some(json!({
                "start_field_uid": f_start,
                "end_field_uid": f_secret_date
            })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} querying hidden sensitive end field must be 403: {denied_end}"
        );
        assert_eq!(denied_end["message_id"], "tables.sensitive.forbidden");
    }

    //    - Sensitive date field WITH view access for editor, WITHOUT edit access (`Locked Deadline`):
    //      can_reschedule == false on query (as start OR end field) AND 403 on reschedule!
    let (st, _, ed_locked_start_q) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_locked_date,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "editor view-only sensitive start query failed: {ed_locked_start_q}"
    );
    assert_eq!(ed_locked_start_q["can_reschedule"], false);

    let (st, _, ed_locked_end_q) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "start_field_uid": f_start,
            "end_field_uid": f_locked_date,
            "mode": "month",
            "range_start": "2026-06-01",
            "range_end": "2026-06-30"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "editor view-only sensitive end query failed: {ed_locked_end_q}"
    );
    assert_eq!(ed_locked_end_q["can_reschedule"], false);

    let (st, _, ed_locked_resched) = send_json(
        &app,
        "POST",
        &cal_reschedule_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "record_uid": r1,
            "start_field_uid": f_start,
            "end_field_uid": f_locked_date,
            "start_date": "2026-06-05",
            "end_date": "2026-06-14",
            "expected_version": 1
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor rescheduling edit-restricted sensitive end field must be 403: {ed_locked_resched}"
    );
    assert_eq!(
        ed_locked_resched["message_id"],
        "tables.sensitive.forbidden"
    );

    // 10. Sensitive primary field redaction on event.title, unscheduled.title & values
    let (st, _, secret_tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T073 Sensitive Primary Table",
            "fields": [
                { "name": "Classified Codename", "field_type": "text", "is_primary": true, "is_required": true },
                { "name": "Target Date", "field_type": "date" }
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
    let sf_date = s_fields[1]["field_uid"].as_str().unwrap().to_owned();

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

    let (st, _, s_rec_sched) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                &sf_primary: "OPERATION-SOLSTICE",
                &sf_date: "2026-06-21"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s_ruid_sched = s_rec_sched["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, s_rec_unsched) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                &sf_primary: "OPERATION-ECLIPSE"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s_ruid_unsched = s_rec_unsched["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Owner sees actual primary titles
    let (st, _, own_s_cal) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/views/calendar/query"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "range_start": "2026-06-01", "range_end": "2026-06-30" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(own_s_cal["events"][0]["title"], "OPERATION-SOLSTICE");
    assert_eq!(
        own_s_cal["unscheduled_records"][0]["title"],
        "OPERATION-ECLIPSE"
    );

    // Viewer gets redacted titles (record_uid) and primary field stripped from values
    let (st, _, vw_s_cal) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{s_tuid}/views/calendar/query"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "range_start": "2026-06-01", "range_end": "2026-06-30" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let vw_s_str = vw_s_cal.to_string();
    assert!(
        !vw_s_str.contains("OPERATION-SOLSTICE") && !vw_s_str.contains("OPERATION-ECLIPSE"),
        "sensitive primary title leaked to viewer: {vw_s_str}"
    );
    assert_eq!(vw_s_cal["events"][0]["title"], s_ruid_sched);
    assert!(vw_s_cal["events"][0]["values"].get(&sf_primary).is_none());
    assert_eq!(vw_s_cal["unscheduled_records"][0]["title"], s_ruid_unsched);
    assert!(
        vw_s_cal["unscheduled_records"][0]["values"]
            .get(&sf_primary)
            .is_none()
    );

    // 11. T071 Common View Lifecycle Regression on `calendar` Views
    let views_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/views");

    // Create shared calendar view (as owner, allow_editor_update: false)
    let (st, _, shared_cal) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "Team Release Calendar",
            "view_type": "calendar",
            "scope": "shared",
            "allow_editor_update": false,
            "config": {
                "calendar": {
                    "start_field_uid": f_start,
                    "end_field_uid": f_end,
                    "default_mode": "month"
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create shared calendar view failed: {shared_cal}"
    );
    let shared_cal_uid = shared_cal["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(shared_cal["view"]["view_type"], "calendar");
    assert_eq!(shared_cal["view"]["scope"], "shared");

    // Create personal calendar view (as editor, week mode + filtered to category = "launch")
    let (st, _, personal_cal) = send_json(
        &app,
        "POST",
        &views_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "name": "My Launch Week",
            "view_type": "calendar",
            "scope": "personal",
            "config": {
                "calendar": {
                    "start_field_uid": f_start,
                    "end_field_uid": f_end,
                    "default_mode": "week"
                },
                "filter": {
                    "logic": "and",
                    "nodes": [
                        { "kind": "condition", "field_uid": f_cat, "operator": "eq", "value": "launch" }
                    ]
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create personal calendar view failed: {personal_cal}"
    );
    let personal_cal_uid = personal_cal["view"]["view_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Query calendar using editor's personal view_uid -> uses saved mode ("week"), fields & filter
    let (st, _, personal_payload) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "view_uid": personal_cal_uid,
            "range_start": "2026-06-08",
            "range_end": "2026-06-14"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "query personal calendar view failed: {personal_payload}"
    );
    assert_eq!(personal_payload["view_uid"], personal_cal_uid);
    assert_eq!(personal_payload["mode"], "week");
    assert_eq!(personal_payload["start_field_uid"], f_start);
    assert_eq!(personal_payload["end_field_uid"], f_end);
    // Only category == "launch" overlapping 06-08..06-14: r1 (06-05..06-09) and r3 (06-13..06-17)!
    assert_eq!(
        event_uids(&personal_payload),
        vec![r1.as_str(), r3.as_str()]
    );

    // Owner querying editor's personal calendar view_uid -> 404 isolation
    let (st, _, iso_err) = send_json(
        &app,
        "POST",
        &cal_query_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "view_uid": personal_cal_uid })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "personal calendar view leaked across users: {iso_err}"
    );

    // Rename shared calendar view (as owner)
    let (st, _, renamed) = send_json(
        &app,
        "PATCH",
        &format!("{views_uri}/{shared_cal_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "Team Milestone Calendar" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "rename shared calendar failed: {renamed}"
    );
    assert_eq!(renamed["view"]["name"], "Team Milestone Calendar");
    assert_eq!(renamed["view"]["view_type"], "calendar");

    // Duplicate shared calendar view (as owner)
    let (st, _, dup) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{shared_cal_uid}/duplicate"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "Team Milestone Calendar Copy", "scope": "shared" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "duplicate shared calendar failed: {dup}"
    );
    let dup_cal_uid = dup["view"]["view_uid"].as_str().unwrap().to_owned();
    assert_eq!(dup["view"]["view_type"], "calendar");
    assert_eq!(dup["view"]["name"], "Team Milestone Calendar Copy");

    // Favorite & set default on shared calendar view (as owner)
    let (st, _, fav) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{shared_cal_uid}/favorite"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "is_favorite": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "favorite calendar failed: {fav}");
    assert_eq!(fav["view"]["is_favorite"], true);

    let (st, _, def) = send_json(
        &app,
        "POST",
        &format!("{views_uri}/{shared_cal_uid}/default"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "shared_default": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "set default calendar failed: {def}");
    assert_eq!(def["view"]["is_default"], true);

    // Verify persistence via GET /views
    let (st, _, listed) = send_json(&app, "GET", &views_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let found_shared = find_view(&listed, &shared_cal_uid).expect("shared calendar view in list");
    assert_eq!(found_shared["name"], "Team Milestone Calendar");
    assert_eq!(found_shared["view_type"], "calendar");
    assert_eq!(found_shared["is_favorite"], true);
    assert_eq!(found_shared["is_default"], true);
    assert!(find_view(&listed, &dup_cal_uid).is_some());

    // Unauthorized viewer & editor get 403 on shared calendar view PATCH & DELETE
    for (label, cookie, csrf) in [("viewer", &vw_c, &vw_csrf), ("editor", &ed_c, &ed_csrf)] {
        let (st, _, upd_err) = send_json(
            &app,
            "PATCH",
            &format!("{views_uri}/{shared_cal_uid}"),
            Some(cookie),
            Some(csrf),
            Some(json!({ "name": "Hijacked Calendar" })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} updating shared calendar view must be 403: {upd_err}"
        );

        let (st, _, del_err) = send_json(
            &app,
            "DELETE",
            &format!("{views_uri}/{shared_cal_uid}"),
            Some(cookie),
            Some(csrf),
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} deleting shared calendar view must be 403: {del_err}"
        );
    }

    // Owner CAN delete duplicated shared calendar view cleanly
    let (st, _, del_ok) = send_json(
        &app,
        "DELETE",
        &format!("{views_uri}/{dup_cal_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "owner delete duplicated calendar failed: {del_ok}"
    );
    assert_eq!(del_ok["deleted"], true);
}
