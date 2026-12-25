//! T070 integration tests: Frozen-Snapshot Batch Update Jobs
//!
//! Covers all 5 REST routes:
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/preview`
//! - `GET  /api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}`
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/commit`
//! - `GET  /api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/errors.csv`
//! - `POST /api/v1/projects/{project_uid}/tables/{table_uid}/batch-jobs/{job_uid}/retry-failed`
//!
//! Verifies:
//! 1. All 3 scopes (`all_filtered`, `selected`, `current_page`) freeze exact targets & diffs.
//! 2. Records inserted after preview are never pulled into the frozen job.
//! 3. Concurrently modified records fail cleanly with `RECORD_VERSION_CONFLICT` while
//!    unmodified items succeed (`partial_failed`) and `tbl_record_history` logs `batch_job_uid`.
//! 4. `errors.csv` has `text/csv; charset=utf-8`, contains ONLY failed items, and neutralizes
//!    spreadsheet formula injection (`=SUM(A1:A2)` -> `'=SUM(A1:A2)`).
//! 5. `retry-failed` retries ONLY failed items (never re-executes or version-bumps succeeded items),
//!    supports `accept_latest_version_for_conflicts` and `override_updates`, and enforces
//!    atomic unique constraints (`UNIQUE_VIOLATION`) per row without corrupting typed indexes.
//! 6. Permission revocations between preview and commit (sensitive column policy tightening,
//!    role downgrade to `viewer`, and project membership removal) abort with `403`/`404`,
//!    zero writes, and zero secret leakage.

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
    let tmp = TempDirGuard::new("t070");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t070"), false, None, None)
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
) -> (StatusCode, HeaderMap, Option<String>, String, Value) {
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
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, set_cookie, raw, val)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (st, _, ck, _, val) = send_raw(app, method, uri, cookie, csrf, body).await;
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

fn find_item<'a>(job: &'a Value, record_uid: &str) -> &'a Value {
    job["items"]
        .as_array()
        .expect("items array")
        .iter()
        .find(|i| i["record_uid"].as_str() == Some(record_uid))
        .unwrap_or_else(|| panic!("missing item for {record_uid} in {job}"))
}

#[tokio::test]
async fn t070_frozen_batch_update_scopes_conflicts_csv_retry_and_revocations() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + two editors + viewer
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t070",
            "team_name": "Nookrel T070 Team",
            "admin_username": "owner70",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf, _owner_uid) = login_user(&app, "owner70").await;

    let mut created_uids = Vec::new();
    for uname in ["editor70", "editor_rm70", "viewer70"] {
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
    let (editor_uid, editor_rm_uid, viewer_uid) = (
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
        Some(json!({ "name": "T070 Batch Update Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [
        (&editor_uid, "editor"),
        (&editor_rm_uid, "editor"),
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

    let (ed_c, ed_csrf, _) = login_user(&app, "editor70").await;
    let (ed_rm_c, ed_rm_csrf, _) = login_user(&app, "editor_rm70").await;
    let (vw_c, vw_csrf, _) = login_user(&app, "viewer70").await;

    // 2. Create table with primary Title, Status, unique Code, integer Score, and sensitive Secret
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "T070 Batch Table",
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
                { "name": "Code", "field_type": "text", "is_unique": true, "is_indexed": true },
                { "name": "Score", "field_type": "integer" },
                { "name": "Secret", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_status = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_code = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_score = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_secret = fields[4]["field_uid"].as_str().unwrap().to_owned();

    // Initially allow editors to view & edit `Secret`, then tighten later to test revocation.
    let initial_secret_policy = json!({
        "sensitive_policy": {
            "enabled": true,
            "classification": "confidential",
            "allow_view_roles": ["team_owner", "project_admin", "editor"],
            "allow_edit_roles": ["team_owner", "project_admin", "editor"],
            "allow_export_roles": ["team_owner"],
            "allow_outbound": false,
            "allow_model": false,
            "allow_agent": false
        }
    });
    let (st, _, pol_res) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_secret}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": initial_secret_policy })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "set initial secret policy failed: {pol_res}"
    );

    let records_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/records");
    let preview_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/preview");

    // Seed R1, R2 (formula-injection title), R3 matching status="todo", plus R_OTHER status="done"
    let create_rec = |title: &str, status: &str, code: &str, score: i64, secret: &str| {
        json!({
            "values": {
                f_title.clone(): title,
                f_status.clone(): status,
                f_code.clone(): code,
                f_score.clone(): score,
                f_secret.clone(): secret
            }
        })
    };

    let (st, _, r1_body) = send_json(
        &app,
        "POST",
        &records_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(create_rec(
            "Alpha Task",
            "todo",
            "CODE-1",
            10,
            "TOP-SECRET-1",
        )),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create R1 failed: {r1_body}");
    let r1 = r1_body["record"]["record_uid"].as_str().unwrap().to_owned();

    let (st, _, r2_body) = send_json(
        &app,
        "POST",
        &records_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(create_rec(
            "=SUM(A1:A2)",
            "todo",
            "CODE-2",
            20,
            "TOP-SECRET-2",
        )),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create R2 failed: {r2_body}");
    let r2 = r2_body["record"]["record_uid"].as_str().unwrap().to_owned();

    let (st, _, r3_body) = send_json(
        &app,
        "POST",
        &records_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(create_rec(
            "Gamma Task",
            "todo",
            "CODE-3",
            30,
            "TOP-SECRET-3",
        )),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create R3 failed: {r3_body}");
    let r3 = r3_body["record"]["record_uid"].as_str().unwrap().to_owned();

    let (st, _, r_other_body) = send_json(
        &app,
        "POST",
        &records_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(create_rec(
            "Other Done",
            "done",
            "CODE-OTHER",
            99,
            "TOP-SECRET-OTHER",
        )),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create R_OTHER failed: {r_other_body}"
    );
    let r_other = r_other_body["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Viewer must be forbidden from previewing a batch update
    let (st, _, vw_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({
            "scope": { "scope": "selected", "record_uids": [r1] },
            "patch_values": { f_score.clone(): 123 }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer must not preview: {vw_prev}"
    );

    // =========================================================================
    // Scenario 1: `all_filtered` frozen snapshot + new R4 + R2 conflict + CSV + retry-failed-only
    // =========================================================================
    let (st, _, job_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "scope": {
                "scope": "all_filtered",
                "filter": {
                    "logic": "and",
                    "nodes": [{
                        "kind": "condition",
                        "field_uid": f_status,
                        "operator": "eq",
                        "value": "todo"
                    }]
                }
            },
            "patch_values": {
                f_status.clone(): "doing",
                f_score.clone(): 50
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "preview all_filtered failed: {job_prev}"
    );
    let job_uid = job_prev["job_uid"].as_str().unwrap().to_owned();
    assert_eq!(job_prev["scope"], "all_filtered");
    assert_eq!(job_prev["status"], "previewed");
    assert_eq!(job_prev["total_count"], 3);
    assert_eq!(job_prev["succeeded_count"], 0);
    assert_eq!(job_prev["failed_count"], 0);
    assert_eq!(job_prev["items"].as_array().unwrap().len(), 3);

    // Verify exact frozen targets & per-item diffs
    let r1_item = find_item(&job_prev, &r1);
    assert_eq!(r1_item["expected_version"], 1);
    assert_eq!(r1_item["record_title"], "Alpha Task");
    assert_eq!(r1_item["status"], "pending");
    assert_eq!(r1_item["diffs"].as_array().unwrap().len(), 2);
    let r1_score_diff = r1_item["diffs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["field_uid"] == f_score)
        .unwrap();
    assert_eq!(r1_score_diff["before"], 10);
    assert_eq!(r1_score_diff["after"], 50);

    let r2_item = find_item(&job_prev, &r2);
    assert_eq!(r2_item["expected_version"], 1);
    assert_eq!(r2_item["record_title"], "=SUM(A1:A2)");

    let r3_item = find_item(&job_prev, &r3);
    assert_eq!(r3_item["expected_version"], 1);
    assert_eq!(r3_item["record_title"], "Gamma Task");

    // GET job endpoint returns matching detail
    let job_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{job_uid}");
    let (st, _, job_get) = send_json(&app, "GET", &job_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK, "get batch job failed: {job_get}");
    assert_eq!(job_get["job_uid"], job_uid);
    assert_eq!(job_get["total_count"], 3);

    // After preview, BEFORE commit:
    // 1) Insert new matching record R4 (status="todo")
    let (st, _, r4_body) = send_json(
        &app,
        "POST",
        &records_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(create_rec(
            "Inserted After Preview",
            "todo",
            "CODE-4",
            40,
            "TOP-SECRET-4",
        )),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create R4 failed: {r4_body}");
    let r4 = r4_body["record"]["record_uid"].as_str().unwrap().to_owned();

    // 2) Concurrently update R2 (v1 -> v2)
    let (st, _, r2_upd) = send_json(
        &app,
        "PATCH",
        &format!("{records_uri}/{r2}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_score.clone(): 25 } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "concurrent update R2 failed: {r2_upd}");
    assert_eq!(r2_upd["record"]["version"], 2);

    // Commit frozen job -> R1 & R3 succeed (v1->v2), R2 fails (RECORD_VERSION_CONFLICT), R4 untouched!
    let commit_uri = format!("{job_uri}/commit");
    let (st, _, job_commit) = send_json(
        &app,
        "POST",
        &commit_uri,
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "commit batch job failed: {job_commit}");
    assert_eq!(job_commit["status"], "partial_failed");
    assert_eq!(job_commit["total_count"], 3);
    assert_eq!(job_commit["succeeded_count"], 2);
    assert_eq!(job_commit["failed_count"], 1);
    assert!(
        job_commit["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["record_uid"] != r4),
        "R4 inserted after preview must NOT be pulled into frozen job"
    );

    let r1_after = find_item(&job_commit, &r1);
    assert_eq!(r1_after["status"], "succeeded");
    assert_eq!(r1_after["applied_version"], 2);
    assert_eq!(r1_after["retry_count"], 0);

    let r3_after = find_item(&job_commit, &r3);
    assert_eq!(r3_after["status"], "succeeded");
    assert_eq!(r3_after["applied_version"], 2);
    assert_eq!(r3_after["retry_count"], 0);

    let r2_after = find_item(&job_commit, &r2);
    assert_eq!(r2_after["status"], "failed");
    assert_eq!(r2_after["error_code"], "RECORD_VERSION_CONFLICT");
    assert!(r2_after["applied_version"].is_null());
    assert_eq!(r2_after["retry_count"], 0);

    // Verify record states & tbl_record_history batch_job_uid logging
    let (st, _, r1_detail) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r1}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r1_detail["record"]["version"], 2);
    assert_eq!(r1_detail["record"]["values"][&f_status], "doing");
    assert_eq!(r1_detail["record"]["values"][&f_score], 50);
    assert!(
        r1_detail["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["action"] == "batch_update"
                && h["batch_job_uid"].as_str() == Some(job_uid.as_str())
                && h["version"] == 2),
        "R1 history must record batch_job_uid: {}",
        r1_detail["history"]
    );

    let (st, _, r2_detail) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r2}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r2_detail["record"]["version"], 2,
        "R2 must not be overwritten"
    );
    assert_eq!(r2_detail["record"]["values"][&f_status], "todo");
    assert_eq!(r2_detail["record"]["values"][&f_score], 25);

    let (st, _, r4_detail) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r4}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r4_detail["record"]["version"], 1,
        "R4 must be completely untouched"
    );
    assert_eq!(r4_detail["record"]["values"][&f_status], "todo");
    assert_eq!(r4_detail["record"]["values"][&f_score], 40);

    let (st, _, r_other_detail) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r_other}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r_other_detail["record"]["version"], 1);
    assert_eq!(r_other_detail["record"]["values"][&f_status], "done");
    assert_eq!(r_other_detail["record"]["values"][&f_score], 99);

    // Download errors.csv -> verify headers, ONLY R2, RECORD_VERSION_CONFLICT, and formula neutralization
    let errors_csv_uri = format!("{job_uri}/errors.csv");
    let (st, csv_headers, _, csv_body, _) =
        send_raw(&app, "GET", &errors_csv_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK, "errors.csv failed: {csv_body}");
    assert_eq!(
        csv_headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/csv; charset=utf-8")
    );
    let cd = csv_headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cd.contains(&format!("batch-errors-{job_uid}.csv")),
        "unexpected Content-Disposition: {cd}"
    );
    let csv_lines: Vec<&str> = csv_body.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        csv_lines.len(),
        2,
        "errors.csv must have header + exactly 1 failed row: {csv_body}"
    );
    assert_eq!(
        csv_lines[0],
        "item_index,record_uid,record_title,expected_version,status,error_code,error_message,retry_count"
    );
    assert!(
        csv_lines[1].contains(&r2),
        "CSV row must include R2: {}",
        csv_lines[1]
    );
    assert!(
        csv_lines[1].contains("RECORD_VERSION_CONFLICT"),
        "CSV row must include RECORD_VERSION_CONFLICT: {}",
        csv_lines[1]
    );
    assert!(
        csv_lines[1].contains("'=SUM(A1:A2)"),
        "CSV row must neutralize formula injection: {}",
        csv_lines[1]
    );
    assert!(
        !csv_lines[1].contains(",=SUM(A1:A2),"),
        "CSV row must NOT contain un-neutralized formula: {}",
        csv_lines[1]
    );
    assert!(!csv_body.contains(&r1), "CSV must not contain succeeded R1");
    assert!(!csv_body.contains(&r3), "CSV must not contain succeeded R3");
    assert!(
        !csv_body.contains(&r4),
        "CSV must not contain out-of-snapshot R4"
    );

    // Retry failed without accepting latest version -> R2 stays failed (retry_count = 1), R1/R3 untouched
    let retry_uri = format!("{job_uri}/retry-failed");
    let (st, _, retry_keep) = send_json(
        &app,
        "POST",
        &retry_uri,
        Some(&own_c),
        Some(&own_csrf),
        None, // empty body must default gracefully!
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "retry-failed (empty body) failed: {retry_keep}"
    );
    assert_eq!(retry_keep["status"], "partial_failed");
    assert_eq!(find_item(&retry_keep, &r2)["status"], "failed");
    assert_eq!(find_item(&retry_keep, &r2)["retry_count"], 1);
    assert_eq!(find_item(&retry_keep, &r1)["retry_count"], 0);
    assert_eq!(find_item(&retry_keep, &r3)["retry_count"], 0);

    // Retry failed WITH accept_latest_version_for_conflicts=true -> ONLY R2 updates (v2->v3)!
    let (st, _, retry_ok) = send_json(
        &app,
        "POST",
        &retry_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "accept_latest_version_for_conflicts": true })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "retry-failed accept latest failed: {retry_ok}"
    );
    assert_eq!(retry_ok["status"], "committed");
    assert_eq!(retry_ok["succeeded_count"], 3);
    assert_eq!(retry_ok["failed_count"], 0);

    let r2_retried = find_item(&retry_ok, &r2);
    assert_eq!(r2_retried["status"], "succeeded");
    assert_eq!(r2_retried["applied_version"], 3);
    assert_eq!(r2_retried["retry_count"], 2);
    assert_eq!(find_item(&retry_ok, &r1)["applied_version"], 2);
    assert_eq!(find_item(&retry_ok, &r1)["retry_count"], 0);
    assert_eq!(find_item(&retry_ok, &r3)["applied_version"], 2);
    assert_eq!(find_item(&retry_ok, &r3)["retry_count"], 0);

    // Confirm live DB versions: R1@v2, R3@v2 (NEVER re-applied!), R2@v3, R4@v1
    for (uid, exp_ver, exp_status, exp_score) in [
        (&r1, 2, "doing", 50),
        (&r2, 3, "doing", 50),
        (&r3, 2, "doing", 50),
        (&r4, 1, "todo", 40),
    ] {
        let (st, _, det) = send_json(
            &app,
            "GET",
            &format!("{records_uri}/{uid}"),
            Some(&own_c),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            det["record"]["version"], exp_ver,
            "version mismatch for {uid}"
        );
        assert_eq!(det["record"]["values"][&f_status], exp_status);
        assert_eq!(det["record"]["values"][&f_score], exp_score);
    }

    // errors.csv after all items succeeded contains ONLY header row
    let (st, _, _, csv_after, _) =
        send_raw(&app, "GET", &errors_csv_uri, Some(&own_c), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let csv_after_lines: Vec<&str> = csv_after.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        csv_after_lines.len(),
        1,
        "expected header only after full retry: {csv_after}"
    );

    // =========================================================================
    // Scenario 2: `selected` & `current_page` scopes + UNIQUE_VIOLATION + `override_updates`
    // =========================================================================
    let (st, _, sel_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "scope": { "scope": "selected", "record_uids": [r1, r4] },
            "patch_values": { f_score.clone(): 77 }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "preview selected failed: {sel_prev}"
    );
    assert_eq!(sel_prev["scope"], "selected");
    assert_eq!(sel_prev["total_count"], 2);
    let sel_job_uid = sel_prev["job_uid"].as_str().unwrap().to_owned();

    let (st, _, sel_commit) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{sel_job_uid}/commit"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "commit selected failed: {sel_commit}");
    assert_eq!(sel_commit["status"], "committed");
    assert_eq!(find_item(&sel_commit, &r1)["applied_version"], 3);
    assert_eq!(find_item(&sel_commit, &r4)["applied_version"], 2);

    // `current_page` scope writing a duplicate value to unique column `Code`
    let (st, _, page_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "scope": { "scope": "current_page", "record_uids": [r3, r4] },
            "patch_values": { f_code.clone(): "CODE-UNIQUE-DUP" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "preview current_page failed: {page_prev}"
    );
    assert_eq!(page_prev["scope"], "current_page");
    let page_job_uid = page_prev["job_uid"].as_str().unwrap().to_owned();

    let (st, _, page_commit) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{page_job_uid}/commit"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "commit current_page failed: {page_commit}"
    );
    assert_eq!(page_commit["status"], "partial_failed");
    assert_eq!(find_item(&page_commit, &r3)["status"], "succeeded");
    assert_eq!(find_item(&page_commit, &r4)["status"], "failed");
    assert_eq!(
        find_item(&page_commit, &r4)["error_code"],
        "UNIQUE_VIOLATION"
    );

    // Retry failed R4 with `override_updates` fixing unique code; R3 stays untouched
    let (st, _, page_retry) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{page_job_uid}/retry-failed"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "override_updates": { f_code.clone(): "CODE-4-FIXED" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "retry override_updates failed: {page_retry}"
    );
    assert_eq!(page_retry["status"], "committed");
    assert_eq!(find_item(&page_retry, &r4)["status"], "succeeded");
    assert_eq!(find_item(&page_retry, &r4)["retry_count"], 1);
    assert_eq!(find_item(&page_retry, &r3)["retry_count"], 0);

    let (st, _, r4_fixed) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r4}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r4_fixed["record"]["values"][&f_code], "CODE-4-FIXED");

    // =========================================================================
    // Scenario 3: Sensitive column policy tightened between preview and commit
    // =========================================================================
    let (st, _, sec_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "scope": { "scope": "selected", "record_uids": [r1] },
            "patch_values": { f_secret.clone(): "EDITOR-TAMPER-999" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "editor secret preview failed: {sec_prev}"
    );
    let sec_job_uid = sec_prev["job_uid"].as_str().unwrap().to_owned();

    // Admin tightens sensitive column policy to admin-only (removing "editor" from view & edit)
    let tightened_policy = json!({
        "sensitive_policy": {
            "enabled": true,
            "classification": "confidential",
            "allow_view_roles": ["team_owner", "project_admin"],
            "allow_edit_roles": ["team_owner", "project_admin"],
            "allow_export_roles": ["team_owner"],
            "allow_outbound": false,
            "allow_model": false,
            "allow_agent": false
        }
    });
    let (st, _, tight_res) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_secret}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": tightened_policy })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "tighten sensitive policy failed: {tight_res}"
    );

    // Editor attempts to commit -> MUST reject with 403, ZERO writes, ZERO secret leak!
    let sec_job_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{sec_job_uid}");
    let (st, _, _, raw_sec_commit, sec_commit_val) = send_raw(
        &app,
        "POST",
        &format!("{sec_job_uri}/commit"),
        Some(&ed_c),
        Some(&ed_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "commit after sensitive policy tightening must be 403: {sec_commit_val}"
    );
    assert_eq!(sec_commit_val["message_id"], "tables.sensitive.forbidden");
    assert!(!raw_sec_commit.contains("TOP-SECRET-1"));
    assert!(!raw_sec_commit.contains("EDITOR-TAMPER-999"));

    // Editor reading job detail or errors.csv MUST NOT leak secret values!
    let (st, _, _, raw_sec_get, sec_get_val) =
        send_raw(&app, "GET", &sec_job_uri, Some(&ed_c), None, None).await;
    assert_eq!(st, StatusCode::OK, "editor get job failed: {sec_get_val}");
    assert!(
        !raw_sec_get.contains("TOP-SECRET-1"),
        "GET batch job must not leak sensitive before value: {raw_sec_get}"
    );
    assert!(
        !raw_sec_get.contains("EDITOR-TAMPER-999"),
        "GET batch job must not leak sensitive patch/after value: {raw_sec_get}"
    );
    assert_eq!(sec_get_val["patch_values"][&f_secret]["__redacted"], true);

    let (st, _, _, raw_sec_csv, _) = send_raw(
        &app,
        "GET",
        &format!("{sec_job_uri}/errors.csv"),
        Some(&ed_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!raw_sec_csv.contains("TOP-SECRET-1"));
    assert!(!raw_sec_csv.contains("EDITOR-TAMPER-999"));

    // Verify R1 still has its original secret untouched!
    let (st, _, r1_check) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r1}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r1_check["record"]["values"][&f_secret], "TOP-SECRET-1");
    assert_eq!(r1_check["record"]["version"], 3);

    // =========================================================================
    // Scenario 4: Editor downgraded to viewer & Editor removed from project between preview and commit
    // =========================================================================
    let (st, _, dg_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "scope": { "scope": "selected", "record_uids": [r1] },
            "patch_values": { f_score.clone(): 888 }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "editor downgrade preview failed: {dg_prev}"
    );
    let dg_job_uid = dg_prev["job_uid"].as_str().unwrap().to_owned();

    // Downgrade editor70 -> viewer
    let (st, _, dg_mem) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "subject_kind": "human",
            "subject_uid": editor_uid,
            "role": "viewer"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "downgrade editor failed: {dg_mem}");

    let (st, _, dg_commit) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{dg_job_uid}/commit"),
        Some(&ed_c),
        Some(&ed_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "downgraded viewer commit must be 403: {dg_commit}"
    );

    // Second editor previews, then is completely removed from project -> 404 & zero writes
    let (st, _, rm_prev) = send_json(
        &app,
        "POST",
        &preview_uri,
        Some(&ed_rm_c),
        Some(&ed_rm_csrf),
        Some(json!({
            "scope": { "scope": "selected", "record_uids": [r1] },
            "patch_values": { f_score.clone(): 999 }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "editor_rm preview failed: {rm_prev}"
    );
    let rm_job_uid = rm_prev["job_uid"].as_str().unwrap().to_owned();

    let (st, _, rm_mem) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members/remove"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "subject_uid": editor_rm_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "remove editor failed: {rm_mem}");

    let rm_job_uri = format!("/api/v1/projects/{puid}/tables/{tuid}/batch-jobs/{rm_job_uid}");
    let (st, _, rm_commit) = send_json(
        &app,
        "POST",
        &format!("{rm_job_uri}/commit"),
        Some(&ed_rm_c),
        Some(&ed_rm_csrf),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "removed member commit must be 404: {rm_commit}"
    );

    let (st, _, rm_get) = send_json(&app, "GET", &rm_job_uri, Some(&ed_rm_c), None, None).await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "removed member GET batch job must be 404: {rm_get}"
    );

    // Confirm R1 had ZERO writes from either revoked actor!
    let (st, _, r1_final) = send_json(
        &app,
        "GET",
        &format!("{records_uri}/{r1}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r1_final["record"]["version"], 3);
    assert_eq!(r1_final["record"]["values"][&f_score], 77);
    assert_eq!(r1_final["record"]["values"][&f_secret], "TOP-SECRET-1");
}
