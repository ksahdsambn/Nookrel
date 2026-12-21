//! T064 integration tests: primary display field switching, field descriptions,
//! default values, required enforcement, atomic unique index under concurrent races,
//! type conversion preview & commit (preserving old values on failure), field deletion
//! impact preview + dependency registry + replace/cancel, and 5-channel sensitive
//! column permissions (`view`, `edit`, `export`, `outbound`, `model`, `agent`).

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
    let tmp = TempDirGuard::new("t064");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t064"), false, None, None)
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

#[tokio::test]
async fn t064_primary_defaults_required_concurrent_unique_conversion_deps_and_sensitive() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + project_admin, editor1, editor2, viewer
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t064",
            "team_name": "Nookrel T064 Team",
            "admin_username": "owner64",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (own_c, own_csrf) = login_user(&app, "owner64").await;

    let mut user_uids = Vec::new();
    for uname in ["padmin64", "editor1_64", "editor2_64", "viewer64"] {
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
        user_uids.push(u["user_uid"].as_str().unwrap().to_owned());
    }
    let (padmin_uid, ed1_uid, ed2_uid, viewer_uid) = (
        user_uids[0].clone(),
        user_uids[1].clone(),
        user_uids[2].clone(),
        user_uids[3].clone(),
    );

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T064 Constraints & Sensitive Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [
        (&padmin_uid, "project_admin"),
        (&ed1_uid, "editor"),
        (&ed2_uid, "editor"),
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

    let (padmin_c, padmin_csrf) = login_user(&app, "padmin64").await;
    let (ed1_c, ed1_csrf) = login_user(&app, "editor1_64").await;
    let (ed2_c, ed2_csrf) = login_user(&app, "editor2_64").await;
    let (viewer_c, _viewer_csrf) = login_user(&app, "viewer64").await;

    // 2. Create table with primary, description, default_value, is_required, is_unique,
    //    conversion column, dependency columns, and sensitive column
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "Employee Assets",
            "fields": [
                {
                    "name": "Name",
                    "field_type": "text",
                    "description": "Display name of the asset",
                    "is_primary": true,
                    "is_required": true
                },
                {
                    "name": "Asset Code",
                    "field_type": "text",
                    "description": "Globally unique asset code",
                    "is_unique": true
                },
                {
                    "name": "Stage",
                    "field_type": "text",
                    "description": "Default workflow stage",
                    "default_value": "draft"
                },
                {
                    "name": "Score Text",
                    "field_type": "text"
                },
                {
                    "name": "Legacy Tag",
                    "field_type": "text"
                },
                {
                    "name": "Modern Tag",
                    "field_type": "text"
                },
                {
                    "name": "Salary Secret",
                    "field_type": "text"
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_name = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_code = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_stage = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_score = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_legacy = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_modern = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_salary = fields[6]["field_uid"].as_str().unwrap().to_owned();

    assert_eq!(fields[0]["description"], "Display name of the asset");
    assert_eq!(fields[1]["description"], "Globally unique asset code");
    assert_eq!(tbl["table"]["primary_field_uid"], f_name);

    // 3. Primary display field switch -> atomic update + cannot delete active primary
    let (st, _, switched) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}/set-primary"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "set-primary failed: {switched}");
    assert_eq!(switched["table"]["primary_field_uid"], f_code);
    let sw_fields = switched["table"]["fields"].as_array().unwrap();
    assert_eq!(sw_fields[0]["is_primary"], json!(false));
    assert_eq!(sw_fields[1]["is_primary"], json!(true));

    // Deleting active primary field is rejected with 409 CONFLICT
    let (st, _, del_prim) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "deleting primary must fail: {del_prim}"
    );

    // 4. Required enforcement (400) & Default value auto-population on create
    let (st, _, req_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "values": { f_code.clone(): "PRE-001" } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "missing required must return 400: {req_err}"
    );

    let (st, _, rec_def) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Row Default",
                f_score.clone(): "100",
                f_legacy.clone(): "legacy-val-1"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create with default failed: {rec_def}"
    );
    assert_eq!(rec_def["record"]["values"][&f_stage], json!("draft"));
    let rec1_uid = rec_def["record"]["record_uid"].as_str().unwrap().to_owned();

    // 5. Concurrent writes of identical unique value (`tokio::join!`): strictly ONE 201, ONE 409
    let create_url = format!("/api/v1/projects/{puid}/tables/{tuid}/records");
    let c_a = send_json(
        &app,
        "POST",
        &create_url,
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Race A",
                f_code.clone(): "UNIQ-001",
                f_score.clone(): "007"
            }
        })),
    );
    let c_b = send_json(
        &app,
        "POST",
        &create_url,
        Some(&ed2_c),
        Some(&ed2_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Race B",
                f_code.clone(): "UNIQ-001",
                f_score.clone(): "007"
            }
        })),
    );
    let ((st_a, _, body_a), (st_b, _, body_b)) = tokio::join!(c_a, c_b);
    let statuses = [st_a, st_b];
    let created_count = statuses
        .iter()
        .filter(|&&s| s == StatusCode::CREATED)
        .count();
    let conflict_count = statuses
        .iter()
        .filter(|&&s| s == StatusCode::CONFLICT)
        .count();
    assert_eq!(
        created_count, 1,
        "strictly one concurrent unique write must succeed: a={st_a} {body_a}, b={st_b} {body_b}"
    );
    assert_eq!(
        conflict_count, 1,
        "strictly one concurrent unique write must conflict: a={st_a} {body_a}, b={st_b} {body_b}"
    );
    let failed_body = if st_a == StatusCode::CONFLICT {
        &body_a
    } else {
        &body_b
    };
    assert!(
        failed_body["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.unique_violation"),
        "expected unique_violation detail, got {failed_body}"
    );
    let rec2_uid = if st_a == StatusCode::CREATED {
        body_a["record"]["record_uid"].as_str().unwrap().to_owned()
    } else {
        body_b["record"]["record_uid"].as_str().unwrap().to_owned()
    };

    // Add 3rd record with non-numeric score `"not-a-num"` for conversion testing
    let (st, _, rec3) = send_json(
        &app,
        "POST",
        &create_url,
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Row Bad Score",
                f_code.clone(): "UNIQ-002",
                f_score.clone(): "not-a-num"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let rec3_uid = rec3["record"]["record_uid"].as_str().unwrap().to_owned();

    // 6. Type conversion preview (`"100"`, `"007"`, `"not-a-num"` -> `integer`)
    let (st, _, prev) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_score}/convert-preview"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "to_type": "integer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "convert-preview failed: {prev}");
    assert_eq!(prev["preview"]["success_count"], json!(1));
    assert_eq!(prev["preview"]["lossy_count"], json!(1));
    assert_eq!(prev["preview"]["failed_count"], json!(1));

    // AbortOnFailure leaves field type & all cells untouched
    let (st, _, abort_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_score}/convert"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "to_type": "integer", "failure_mode": "abort_on_failure" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "abort_on_failure should fail: {abort_res}"
    );

    // Commit with failure_mode: "keep_old" preserves failed cell untouched (never cleared!)
    let (st, _, conv_ok) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_score}/convert"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "to_type": "integer", "failure_mode": "keep_old" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "convert keep_old failed: {conv_ok}");
    assert_eq!(conv_ok["result"]["converted_count"], json!(2));
    assert_eq!(conv_ok["result"]["lossy_count"], json!(1));
    assert_eq!(conv_ok["result"]["preserved_failed_count"], json!(1));

    let (st, _, page_after_conv) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&ed1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let recs = page_after_conv["records"].as_array().unwrap();
    assert_eq!(
        recs.len(),
        3,
        "strictly 3 records must exist after unique race"
    );
    let find_val = |ruid: &str| {
        recs.iter().find(|r| r["record_uid"] == ruid).unwrap()["values"][&f_score].clone()
    };
    assert_eq!(find_val(&rec1_uid), json!(100));
    assert_eq!(find_val(&rec2_uid), json!(7));
    assert_eq!(
        find_val(&rec3_uid),
        json!("not-a-num"),
        "failed cell MUST preserve original old value and never be cleared"
    );

    // 7. Dependency registry + delete preview + unconfirmed reject + replace delete
    let (st, _, dep_created) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_legacy}/dependencies"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({
            "consumer_kind": "formula",
            "consumer_uid": "fld_total_formula",
            "consumer_label": "Total Formula"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "register dep failed: {dep_created}"
    );
    assert_eq!(
        dep_created["dependency"]["consumer_uid"],
        "fld_total_formula"
    );

    let (st, _, deps_list) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_legacy}/dependencies"),
        Some(&ed1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(deps_list["dependencies"].as_array().unwrap().len(), 1);

    let (st, _, del_prev) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_legacy}/delete-preview"),
        Some(&ed1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete-preview failed: {del_prev}");
    assert_eq!(del_prev["preview"]["non_empty_record_count"], json!(1));
    assert_eq!(del_prev["preview"]["can_delete_directly"], json!(false));
    assert_eq!(
        del_prev["preview"]["dependencies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Unconfirmed delete rejected with 400 and mutates nothing
    let (st, _, unconf) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_legacy}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "confirm": false })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "unconfirmed delete must return 400: {unconf}"
    );

    // Confirmed delete without replacement rejected with 409 due to dependency
    let (st, _, no_rep) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_legacy}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "delete without replacement must return 409: {no_rep}"
    );

    // Confirmed delete WITH replacement migrates dependencies and soft-deletes old field
    let (st, _, del_ok) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_legacy}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({
            "confirm": true,
            "replacement_field_uid": f_modern
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "delete with replacement failed: {del_ok}"
    );
    assert_eq!(del_ok["result"]["deleted_field_uid"], f_legacy);
    assert_eq!(del_ok["result"]["replaced_with_field_uid"], f_modern);
    assert_eq!(del_ok["result"]["rebound_dependency_count"], json!(1));

    let (st, _, modern_deps) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_modern}/dependencies"),
        Some(&ed1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(modern_deps["dependencies"].as_array().unwrap().len(), 1);
    assert_eq!(
        modern_deps["dependencies"][0]["consumer_uid"],
        "fld_total_formula"
    );

    let (st, _, tbl_after_del) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&ed1_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !tbl_after_del["table"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field_uid"] == f_legacy),
        "deleted field must no longer appear in active schema"
    );

    // 8. Sensitive column permissions (admin-only config + all channels: view/edit/export/outbound/model/agent)
    let sensitive_policy = json!({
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

    // Non-admin editor cannot configure sensitive_policy
    let (st, _, non_adm_pol) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_salary}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "config": sensitive_policy })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor must not set sensitive policy: {non_adm_pol}"
    );
    assert_eq!(non_adm_pol["message_id"], "tables.sensitive.forbidden");

    // Admin (team_owner) configures sensitive_policy
    let (st, _, adm_pol) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_salary}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "config": sensitive_policy })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "admin setting sensitive policy failed: {adm_pol}"
    );

    // Team owner writes raw secret into sensitive column
    let secret = "SALARY-999999";
    let (st, _, own_edit) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_salary.clone(): secret } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "owner edit sensitive failed: {own_edit}"
    );
    assert_eq!(own_edit["record"]["values"][&f_salary], json!(secret));

    // Project admin can VIEW raw secret, CANNOT EDIT (403), CANNOT EXPORT (omitted)
    let (st, _, raw_padmin, padmin_view) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&padmin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(raw_padmin.contains(secret));
    let pa_rec1 = padmin_view["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_uid"] == rec1_uid)
        .unwrap();
    assert_eq!(pa_rec1["values"][&f_salary], json!(secret));

    let (st, _, padmin_edit) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1_uid}"),
        Some(&padmin_c),
        Some(&padmin_csrf),
        Some(json!({ "values": { f_salary.clone(): "TAMPER-000" } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "padmin edit must be 403: {padmin_edit}"
    );
    assert_eq!(padmin_edit["message_id"], "tables.sensitive.forbidden");

    let (st, _, raw_pa_exp, _) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/channel-view?channel=export"),
        Some(&padmin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_pa_exp.contains(secret),
        "unauthorized export must omit secret"
    );

    // Unauthorized editor & viewer:
    // - `view` gets `{ "__redacted": true }` with ZERO occurrence of raw secret
    for (label, ck) in [("editor", &ed1_c), ("viewer", &viewer_c)] {
        let (st, _, raw, body) = send_json_raw(
            &app,
            "GET",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{label} list_records failed");
        assert!(
            !raw.contains(secret),
            "{label} view MUST NOT leak raw secret in response body"
        );
        let r1 = body["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["record_uid"] == rec1_uid)
            .unwrap();
        assert_eq!(r1["values"][&f_salary]["__redacted"], json!(true));
    }

    // Editor cannot edit sensitive field via PATCH, POST, or batch
    let (st, _, ed_patch) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1_uid}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "values": { f_salary.clone(): "HACKED" } })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(ed_patch["message_id"], "tables.sensitive.forbidden");

    let (st, _, ed_post) = send_json(
        &app,
        "POST",
        &create_url,
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "values": { f_name.clone(): "Sneaky", f_salary.clone(): "HACKED" } })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(ed_post["message_id"], "tables.sensitive.forbidden");

    let cur_schema_ver = adm_pol["schema_version"].as_i64().unwrap();
    let (st, _, ed_batch) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/batch"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({
            "expected_schema_version": cur_schema_ver,
            "items": [
                { "op": "create", "values": { f_name.clone(): "Batch Sneaky", f_salary.clone(): "HACKED" } }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(ed_batch["message_id"], "tables.sensitive.forbidden");

    // Editor updating a NON-sensitive field on rec1 succeeds and returned JSON still redacts secret!
    let (st, _, raw_ed_ok, ed_ok) = send_json_raw(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1_uid}"),
        Some(&ed1_c),
        Some(&ed1_csrf),
        Some(json!({ "values": { f_modern.clone(): "safe-update" } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "non-sensitive edit failed: {ed_ok}");
    assert!(
        !raw_ed_ok.contains(secret),
        "PATCH response must not leak sensitive value"
    );
    assert_eq!(
        ed_ok["record"]["values"][&f_salary]["__redacted"],
        json!(true)
    );

    // Team owner EXPORT succeeds (sees raw secret), while OUTBOUND / MODEL / AGENT omit completely
    let (st, _, raw_own_exp, own_exp) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/channel-view?channel=export"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "owner export failed: {own_exp}");
    assert!(
        raw_own_exp.contains(secret),
        "authorized owner export must contain secret"
    );

    for (qs, ck) in [
        ("channel=export", &ed1_c),
        ("channel=outbound", &own_c),
        ("channel=model&subject_kind=human", &own_c),
        ("channel=model", &own_c),
        ("channel=agent&subject_kind=agent", &own_c),
        ("channel=agent&subject_kind=agent", &ed1_c),
    ] {
        let (st, _, raw, body) = send_json_raw(
            &app,
            "GET",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records/channel-view?{qs}"),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "channel-view {qs} failed: {body}");
        assert!(
            !raw.contains(secret),
            "channel {qs} MUST completely omit raw secret: {raw}"
        );
        let r1 = body["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["record_uid"] == rec1_uid)
            .unwrap();
        assert!(
            r1["values"].get(&f_salary).is_none(),
            "channel {qs} must omit sensitive key completely (not marker)"
        );
    }
}

#[tokio::test]
async fn t064_sensitive_hardening_convert_aggregate_options_and_channel_impersonation() {
    let (app, _services, _tmp) = make_app().await;

    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t064",
            "team_name": "Nookrel T064 Hardening",
            "admin_username": "owner64h",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (own_c, own_csrf) = login_user(&app, "owner64h").await;

    let mut uids = Vec::new();
    for uname in ["editor64h", "viewer64h"] {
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
        uids.push(u["user_uid"].as_str().unwrap().to_owned());
    }
    let (ed_uid, vw_uid) = (uids[0].clone(), uids[1].clone());

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T064 Hardening Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&ed_uid, "editor"), (&vw_uid, "viewer")] {
        let (st, _, m) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add {role} failed: {m}");
    }
    let (ed_c, ed_csrf) = login_user(&app, "editor64h").await;
    let (vw_c, vw_csrf) = login_user(&app, "viewer64h").await;

    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "Secrets", "primary_field_name": "Title" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_title = tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let admin_only_agent_allowed = json!({
        "enabled": true,
        "allow_view_roles": ["project_admin", "team_owner"],
        "allow_edit_roles": ["project_admin", "team_owner"],
        "allow_export_roles": ["project_admin", "team_owner"],
        "allow_outbound": false,
        "allow_model": true,
        "allow_agent": true
    });

    let (st, _, f_budget_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "sec_budget",
            "field_type": "currency",
            "config": {
                "currency": "USD",
                "sensitive_policy": admin_only_agent_allowed
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "add sec_budget failed: {f_budget_res}"
    );
    let f_budget = f_budget_res["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, f_tier_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "sec_tier",
            "field_type": "single_select",
            "config": {
                "options": [{ "id": "opt_vip", "label": "VIP", "color": "gold" }],
                "sensitive_policy": admin_only_agent_allowed
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "add sec_tier failed: {f_tier_res}");
    let f_tier = f_tier_res["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, f_code_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "sec_code",
            "field_type": "text",
            "config": {
                "sensitive_policy": admin_only_agent_allowed
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "add sec_code failed: {f_code_res}");
    let f_code = f_code_res["field"]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, rec_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "values": {
                f_title: "Deal Alpha",
                f_budget.clone(): { "amount": "9999.50", "currency": "USD" },
                f_tier.clone(): "opt_vip",
                f_code.clone(): "42000"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create secret record failed: {rec_res}"
    );

    // 1. Viewer calling convert-preview, aggregate, and option-impact on sensitive columns -> 403
    let (st, _, body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}/convert-preview"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "to_type": "integer" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer convert-preview must be 403: {body}"
    );

    let (st, _, body) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_budget}/aggregate"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer aggregate must be 403: {body}"
    );

    let (st, _, body) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_tier}/options/opt_vip/impact"),
        Some(&vw_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer option-impact must be 403: {body}"
    );

    // 2. Non-admin Editor calling convert-preview, convert, and delete_field on sensitive column -> 403
    let (st, _, body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}/convert-preview"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "to_type": "integer" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor convert-preview on sensitive field must be 403: {body}"
    );

    let (st, _, body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}/convert"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "to_type": "integer", "failure_mode": "keep_old" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor convert on sensitive field must be 403: {body}"
    );

    let (st, _, body) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "editor delete_field on sensitive field must be 403: {body}"
    );

    // 3. Non-admin Viewer calling channel-view?channel=agent (even when allow_agent: true) -> zero leak!
    for qs in [
        "channel=agent",
        "channel=agent&subject_kind=agent",
        "channel=model",
        "channel=model&subject_kind=model",
    ] {
        let (st, _, raw, ch_body) = send_json_raw(
            &app,
            "GET",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records/channel-view?{qs}"),
            Some(&vw_c),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "viewer channel-view {qs} failed: {ch_body}"
        );
        assert!(
            !raw.contains("42000") && !raw.contains("9999.50"),
            "viewer impersonating {qs} leaked sensitive data: {raw}"
        );
        let rec0 = &ch_body["records"][0]["values"];
        assert!(rec0.get(&f_code).is_none(), "{qs} must omit sec_code");
        assert!(rec0.get(&f_budget).is_none(), "{qs} must omit sec_budget");
    }

    // 4. Admin calling convert-preview & convert preserves sensitive_policy!
    let (st, _, prev) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}/convert-preview"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "to_type": "integer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "admin convert-preview failed: {prev}");

    let (st, _, conv) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_code}/convert"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "to_type": "integer",
            "to_config": {},
            "failure_mode": "keep_old"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "admin convert failed: {conv}");

    let (st, _, tbl_after) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let converted_field = tbl_after["table"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["field_uid"] == f_code)
        .unwrap();
    assert_eq!(converted_field["field_type"], json!("integer"));
    assert_eq!(
        converted_field["config"]["sensitive_policy"]["enabled"],
        json!(true),
        "convert MUST preserve sensitive_policy: {converted_field}"
    );
}
