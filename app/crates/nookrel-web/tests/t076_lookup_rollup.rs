//! T076 integration tests: Live Lookup & Rollup derived field materialization,
//! PRD §7.4 Supplier & Asset $30 USD transfer scenario, mixed-currency guard without FX,
//! sensitive source anti-leakage across Lookup + all 6 Rollup ops (view, query, detail,
//! export, and agent channels), read-only enforcement, invalid config rejection, and
//! field dependency registration in `tbl_field_dependencies` & `tbl_formula_deps`.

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
    let tmp = TempDirGuard::new("t076");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t076"), false, None, None)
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

async fn add_field(
    app: &axum::Router,
    project_uid: &str,
    table_uid: &str,
    payload: Value,
    cookie: &str,
    csrf: &str,
) -> String {
    let (st, _, body) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}/fields"),
        Some(cookie),
        Some(csrf),
        Some(payload),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "add_field failed: {body}");
    body["field"]["field_uid"].as_str().unwrap().to_owned()
}

fn find_record<'a>(records: &'a Value, record_uid: &str) -> &'a Value {
    records
        .as_array()
        .expect("records array")
        .iter()
        .find(|r| r["record_uid"].as_str() == Some(record_uid))
        .unwrap_or_else(|| panic!("record {record_uid} not found in {records}"))
}

#[tokio::test]
async fn t076_lookup_rollup_prd_7_4_mixed_currency_sensitive_anti_leak_and_deps() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Bootstrap root_admin/team_owner + create viewer user
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t076",
            "team_name": "Nookrel T076 Team",
            "admin_username": "owner_t076",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (owner_ck, owner_csrf) = login_user(&app, "owner_t076").await;

    let (st, _, viewer_user) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "username": "viewer_t076", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create viewer failed: {viewer_user}"
    );
    let viewer_uid = viewer_user["user_uid"].as_str().unwrap().to_owned();
    let (viewer_ck, viewer_csrf) = login_user(&app, "viewer_t076").await;

    // Create project + add viewer
    let (st, _, prj_body) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "Procurement Ops" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let prj_uid = prj_body["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, add_mem) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/members"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "subject_kind": "human",
            "subject_uid": viewer_uid,
            "role": "viewer"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "add viewer failed: {add_mem}");

    // 2. Create Suppliers & Assets tables
    let (st, _, sup_tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Suppliers",
            "fields": [{ "name": "name", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create Suppliers failed: {sup_tbl}"
    );
    let tbl_sup = sup_tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fld_sup_name = sup_tbl["table"]["primary_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, ast_tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Assets",
            "fields": [{ "name": "title", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create Assets failed: {ast_tbl}");
    let tbl_ast = ast_tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fld_ast_title = ast_tbl["table"]["primary_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Add Assets fields: value (currency USD), category (single_select), secret_cost (sensitive decimal)
    let fld_ast_value = add_field(
        &app,
        &prj_uid,
        &tbl_ast,
        json!({
            "name": "value",
            "field_type": "currency",
            "config": { "default_currency": "USD", "scale": 2 }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    let fld_ast_category = add_field(
        &app,
        &prj_uid,
        &tbl_ast,
        json!({
            "name": "category",
            "field_type": "single_select",
            "config": {
                "options": [
                    { "id": "laptop", "label": "Laptop", "color": "#2563eb", "order": 0 },
                    { "id": "monitor", "label": "Monitor", "color": "#16a34a", "order": 1 }
                ]
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    let fld_ast_secret = add_field(
        &app,
        &prj_uid,
        &tbl_ast,
        json!({
            "name": "secret_cost",
            "field_type": "decimal",
            "config": {
                "scale": 2,
                "sensitive_policy": {
                    "enabled": true,
                    "classification": "confidential",
                    "allow_view_roles": ["project_admin", "team_owner"],
                    "allow_edit_roles": ["project_admin", "team_owner"],
                    "allow_export_roles": ["team_owner"],
                    "allow_outbound": false,
                    "allow_model": false,
                    "allow_agent": false
                }
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // Create bidirectional 1:N relation Suppliers.Assets <-> Assets.Supplier
    let (st, _, rel_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Assets",
            "target_table_uid": tbl_ast,
            "cardinality": "one_to_many",
            "is_bidirectional": true,
            "inverse_field_name": "Supplier"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create relation failed: {rel_body}"
    );
    let fld_sup_assets = rel_body["source_field_uid"].as_str().unwrap().to_owned();
    let fld_ast_supplier = rel_body["reverse_field_uid"].as_str().unwrap().to_owned();

    // Validation check: invalid lookup/rollup configs must return HTTP 400
    let (st, _, bad_lkp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/fields"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "bad_lookup",
            "field_type": "lookup",
            "config": {
                "relation_field_uid": "fld_nonexistent",
                "target_field_uid": fld_sup_name
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "invalid relation on lookup must return 400: {bad_lkp}"
    );

    let (st, _, bad_rlp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/fields"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "bad_rollup",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": "fld_missing_target",
                "op": "sum"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "missing target_field_uid on rollup must return 400: {bad_rlp}"
    );

    // 3. Add Lookup on Assets: supplier_name -> Suppliers.name
    let fld_ast_sup_name = add_field(
        &app,
        &prj_uid,
        &tbl_ast,
        json!({
            "name": "supplier_name",
            "field_type": "lookup",
            "config": {
                "relation_field_uid": fld_ast_supplier,
                "target_field_uid": fld_sup_name
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // 4. Add all 6 Rollups on Suppliers over Assets.value & Assets.category
    let fld_sup_total = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "asset_total",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_value,
                "op": "sum"
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_sup_count = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "asset_count",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_value,
                "op": "count"
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_sup_unique = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "asset_unique",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_category,
                "op": "count_unique"
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_sup_avg = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "asset_avg",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_value,
                "op": "avg"
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_sup_min = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "asset_min",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_value,
                "op": "min"
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_sup_max = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "asset_max",
            "field_type": "rollup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_value,
                "op": "max"
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // 5. Seed Supplier A & Supplier B, verify manual write to lookup/rollup is rejected (400)
    let (st, _, sup_a_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "values": { fld_sup_name.clone(): "Supplier A" } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create Supplier A failed: {sup_a_body}"
    );
    let sup_a = sup_a_body["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, sup_b_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "values": { fld_sup_name.clone(): "Supplier B" } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create Supplier B failed: {sup_b_body}"
    );
    let sup_b = sup_b_body["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, ro_err) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/{sup_a}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "values": { fld_sup_total.clone(): { "amount": "999.00", "currency": "USD" } } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "manual write to rollup must be rejected: {ro_err}"
    );
    assert!(
        ro_err["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.system_readonly"),
        "expected system_readonly error, got: {ro_err}"
    );

    // Create Asset 1 ($100.00 USD, laptop, secret_cost=12345.67) and link to Supplier A
    let (st, _, ast_1_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "values": {
                fld_ast_title.clone(): "Asset 1",
                fld_ast_value.clone(): { "amount": "100.00", "currency": "USD" },
                fld_ast_category.clone(): "laptop",
                fld_ast_secret.clone(): "12345.67"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create Asset 1 failed: {ast_1_body}"
    );
    let ast_1 = ast_1_body["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Verify manual write to lookup field is also rejected (400 table.field.system_readonly)
    let (st, _, ro_lkp_err) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records/{ast_1}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "values": { fld_ast_sup_name.clone(): ["Forged Supplier"] } })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "manual write to lookup must be rejected: {ro_lkp_err}"
    );
    assert!(
        ro_lkp_err["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.system_readonly"),
        "expected system_readonly error on lookup write, got: {ro_lkp_err}"
    );

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a], "replace_existing": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Rename Supplier A -> "Supplier A Renamed" and verify live Lookup on Asset 1 via GET /records & GET /records/{ruid}
    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/{sup_a}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "values": { fld_sup_name.clone(): "Supplier A Renamed" } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, ast_list) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ast_1_row = find_record(&ast_list["records"], &ast_1);
    assert_eq!(
        ast_1_row["values"][&fld_ast_sup_name],
        json!(["Supplier A Renamed"])
    );

    let (st, _, ast_detail) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records/{ast_1}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        ast_detail["record"]["values"][&fld_ast_sup_name],
        json!(["Supplier A Renamed"])
    );

    // Verify Supplier A initial rollup sum is $100.00 USD before adding Asset 2
    let (st, _, sup_a_before) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/{sup_a}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        sup_a_before["record"]["values"][&fld_sup_total],
        json!({ "amount": "100.00", "currency": "USD" })
    );

    // 6. Add Asset 2 ($30.00 USD, monitor) linked to Supplier A -> verify ALL 6 rollups update immediately
    let (st, _, ast_2_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "values": {
                fld_ast_title.clone(): "Asset 2",
                fld_ast_value.clone(): { "amount": "30.00", "currency": "USD" },
                fld_ast_category.clone(): "monitor"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create Asset 2 failed: {ast_2_body}"
    );
    let ast_2 = ast_2_body["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records/{ast_2}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a], "replace_existing": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, sup_list) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sup_a_row = find_record(&sup_list["records"], &sup_a);
    assert_eq!(
        sup_a_row["values"][&fld_sup_total],
        json!({ "amount": "130.00", "currency": "USD" })
    );
    assert_eq!(sup_a_row["values"][&fld_sup_count], json!(2));
    assert_eq!(sup_a_row["values"][&fld_sup_unique], json!(2));
    assert_eq!(
        sup_a_row["values"][&fld_sup_avg],
        json!({ "amount": "65.00", "currency": "USD" })
    );
    assert_eq!(
        sup_a_row["values"][&fld_sup_min],
        json!({ "amount": "30.00", "currency": "USD" })
    );
    assert_eq!(
        sup_a_row["values"][&fld_sup_max],
        json!({ "amount": "100.00", "currency": "USD" })
    );

    // 7. Transfer Asset 2 ($30.00 USD) from Supplier A -> Supplier B via PUT .../relations/{fuid}
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records/{ast_2}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_b], "replace_existing": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, sup_after_transfer) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sup_a_after = find_record(&sup_after_transfer["records"], &sup_a);
    let sup_b_after = find_record(&sup_after_transfer["records"], &sup_b);
    assert_eq!(
        sup_a_after["values"][&fld_sup_total],
        json!({ "amount": "100.00", "currency": "USD" })
    );
    assert_eq!(sup_a_after["values"][&fld_sup_count], json!(1));
    assert_eq!(
        sup_b_after["values"][&fld_sup_total],
        json!({ "amount": "30.00", "currency": "USD" })
    );
    assert_eq!(sup_b_after["values"][&fld_sup_count], json!(1));

    // 8. Mixed Currency Guard: Link CNY 50.00 asset to Supplier B (which has USD 30.00)
    let (st, _, ast_cny_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "values": {
                fld_ast_title.clone(): "Asset CNY",
                fld_ast_value.clone(): { "amount": "50.00", "currency": "CNY" },
                fld_ast_category.clone(): "monitor"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create Asset CNY failed: {ast_cny_body}"
    );
    let ast_cny = ast_cny_body["record"]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_uid}/tables/{tbl_ast}/records/{ast_cny}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_b], "replace_existing": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, raw_sup_b, sup_b_mixed) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/{sup_b}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    for fld_uid in [&fld_sup_total, &fld_sup_avg, &fld_sup_min, &fld_sup_max] {
        let cell = &sup_b_mixed["record"]["values"][fld_uid];
        assert_eq!(
            cell["__error"],
            json!(true),
            "expected error cell for {fld_uid}: {cell}"
        );
        assert_eq!(
            cell["code"],
            json!("currency.mixed_without_fx"),
            "expected mixed_without_fx for {fld_uid}: {cell}"
        );
    }
    assert!(
        !raw_sup_b.contains("\"80.00\""),
        "must never silently mix USD 30 + CNY 50 into 80.00: {raw_sup_b}"
    );

    // 9. Sensitive Source Anti-Leakage: Lookup + ALL 6 Rollups targeting Assets.secret_cost
    let fld_sec_lookup = add_field(
        &app,
        &prj_uid,
        &tbl_sup,
        json!({
            "name": "secret_lookup",
            "field_type": "lookup",
            "config": {
                "relation_field_uid": fld_sup_assets,
                "target_field_uid": fld_ast_secret
            }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let mut secret_derived_uids = vec![fld_sec_lookup.clone()];
    for op in ["count", "count_unique", "sum", "avg", "min", "max"] {
        let uid = add_field(
            &app,
            &prj_uid,
            &tbl_sup,
            json!({
                "name": format!("secret_rollup_{op}"),
                "field_type": "rollup",
                "config": {
                    "relation_field_uid": fld_sup_assets,
                    "target_field_uid": fld_ast_secret,
                    "op": op
                }
            }),
            &owner_ck,
            &owner_csrf,
        )
        .await;
        secret_derived_uids.push(uid);
    }

    // 9a. Admin sees exact sensitive values & counts on Supplier A
    let (st, _, sup_a_admin) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/{sup_a}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_vals = &sup_a_admin["record"]["values"];
    assert_eq!(admin_vals[&secret_derived_uids[0]], json!(["12345.67"])); // lookup
    assert_eq!(admin_vals[&secret_derived_uids[1]], json!(1)); // count
    assert_eq!(admin_vals[&secret_derived_uids[2]], json!(1)); // count_unique
    assert_eq!(admin_vals[&secret_derived_uids[3]], json!("12345.67")); // sum
    assert_eq!(admin_vals[&secret_derived_uids[4]], json!("12345.67")); // avg
    assert_eq!(admin_vals[&secret_derived_uids[5]], json!("12345.67")); // min
    assert_eq!(admin_vals[&secret_derived_uids[6]], json!("12345.67")); // max

    let expected_redacted = json!({
        "__redacted": true,
        "reason": "sensitive_source"
    });

    // 9b. Viewer on GET /records -> redacted sentinel for Lookup + all 6 Rollups, ZERO raw secret leak
    let (st, _, raw_viewer_list, viewer_list) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records"),
        Some(&viewer_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_viewer_list.contains("12345.67"),
        "secret_cost leaked in GET /records: {raw_viewer_list}"
    );
    let v_sup_a_list = find_record(&viewer_list["records"], &sup_a);
    for fuid in &secret_derived_uids {
        assert_eq!(
            v_sup_a_list["values"][fuid], expected_redacted,
            "GET /records must redact {fuid}"
        );
    }

    // 9c. Viewer on POST /records/query -> redacted sentinel for Lookup + all 6 Rollups, ZERO leak
    let (st, _, raw_viewer_query, viewer_query) = send_json_raw(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/query"),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "query_records failed: {raw_viewer_query}"
    );
    assert!(
        !raw_viewer_query.contains("12345.67"),
        "secret_cost leaked in POST /records/query: {raw_viewer_query}"
    );
    let v_sup_a_query = find_record(&viewer_query["records"], &sup_a);
    for fuid in &secret_derived_uids {
        assert_eq!(
            v_sup_a_query["values"][fuid], expected_redacted,
            "POST /records/query must redact {fuid}"
        );
    }

    // 9d. Viewer on GET /records/{ruid} -> redacted sentinel for Lookup + all 6 Rollups, ZERO leak
    let (st, _, raw_viewer_detail, viewer_detail) = send_json_raw(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/{sup_a}"),
        Some(&viewer_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_viewer_detail.contains("12345.67"),
        "secret_cost leaked in GET /records/{{ruid}}: {raw_viewer_detail}"
    );
    for fuid in &secret_derived_uids {
        assert_eq!(
            viewer_detail["record"]["values"][fuid], expected_redacted,
            "GET /records/{{ruid}} must redact {fuid}"
        );
    }

    // 9e. Viewer on GET /records/channel-view?channel=export AND channel=agent -> completely OMITTED
    for ch in ["export", "agent"] {
        let (st, _, raw_ch, ch_body) = send_json_raw(
            &app,
            "GET",
            &format!(
                "/api/v1/projects/{prj_uid}/tables/{tbl_sup}/records/channel-view?channel={ch}"
            ),
            Some(&viewer_ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "channel-view {ch} failed: {raw_ch}");
        assert!(
            !raw_ch.contains("12345.67"),
            "secret_cost leaked on channel={ch}: {raw_ch}"
        );
        let rec_ch = find_record(&ch_body["records"], &sup_a);
        let vals_obj = rec_ch["values"].as_object().unwrap();
        for fuid in &secret_derived_uids {
            assert!(
                !vals_obj.contains_key(fuid),
                "channel={ch} must completely omit sensitive derived field {fuid}, got: {vals_obj:?}"
            );
        }
    }

    // 10. Dependency Registration Check: delete-preview on Assets.value lists rollup dependents
    let (st, _, del_prev) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_uid}/tables/{tbl_ast}/fields/{fld_ast_value}/delete-preview"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete-preview failed: {del_prev}");
    assert_eq!(del_prev["preview"]["can_delete_directly"], json!(false));
    let deps = del_prev["preview"]["dependencies"].as_array().unwrap();
    let dep_uids: Vec<&str> = deps
        .iter()
        .filter_map(|d| d["consumer_uid"].as_str())
        .collect();
    assert!(
        dep_uids.contains(&fld_sup_total.as_str()),
        "asset_total rollup ({fld_sup_total}) must appear in delete-preview dependencies: {deps:?}"
    );
    assert!(
        dep_uids.contains(&fld_sup_count.as_str()),
        "asset_count rollup ({fld_sup_count}) must appear in delete-preview dependencies: {deps:?}"
    );

    // Also verify relation field delete-preview lists rollup dependents
    let (st, _, rel_del_prev) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_uid}/tables/{tbl_sup}/fields/{fld_sup_assets}/delete-preview"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "relation delete-preview failed: {rel_del_prev}"
    );
    let rel_deps = rel_del_prev["preview"]["dependencies"].as_array().unwrap();
    let rel_dep_uids: Vec<&str> = rel_deps
        .iter()
        .filter_map(|d| d["consumer_uid"].as_str())
        .collect();
    assert!(
        rel_dep_uids.contains(&fld_sup_total.as_str()),
        "asset_total rollup must appear on relation field delete-preview: {rel_deps:?}"
    );
}
