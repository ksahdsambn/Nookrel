//! T077 integration tests: Bilingual formula function catalog, restricted AST validation
//! with exact `line:col` spans and `zh-CN`/`en` messages, rename-resilient `{fld_xxx}`
//! canonicalization and dynamic `display_expression` rendering, sensitive-column preview
//! redaction, inline formula field creation (atomic `422` rejection), same-table AND
//! cross-table cycle detection (`422` with zero DB writes), T064 dependency registry
//! integration, and RBAC (`viewer` receives `403` on `PUT .../formula`).

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::HashSet;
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
    let tmp = TempDirGuard::new("t077");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t077"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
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
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, val)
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

#[tokio::test]
async fn t077_formula_catalog_rename_resilience_diagnostics_cycles_and_rbac() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Bootstrap owner + create viewer user & project
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t077",
            "team_name": "Nookrel T077 Team",
            "admin_username": "owner_t077",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (owner_ck, owner_csrf) = login_user(&app, "owner_t077").await;

    let (st, _, viewer_user) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "username": "viewer_t077", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create viewer failed: {viewer_user}"
    );
    let viewer_uid = viewer_user["user_uid"].as_str().unwrap().to_owned();
    let (viewer_ck, viewer_csrf) = login_user(&app, "viewer_t077").await;

    let (st, _, prj_body) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "Formula Workspace" })),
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

    // 2. Create TableA ("Orders") with Price, Qty, SecretMargin, and a sample record
    let (st, _, tbl_a_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "TableA",
            "fields": [{ "name": "Title", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create TableA failed: {tbl_a_body}"
    );
    let tbl_a = tbl_a_body["table"]["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let fld_a_title = tbl_a_body["table"]["primary_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let fld_price = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({
            "name": "Price",
            "field_type": "currency",
            "config": { "default_currency": "USD", "scale": 2 }
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    let fld_qty = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({
            "name": "Qty",
            "field_type": "integer"
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    let fld_secret = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({
            "name": "SecretMargin",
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

    // Insert one record so validate preview has live data to evaluate
    let (st, _, rec_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "values": {
                fld_a_title.clone(): "Order-001",
                fld_price.clone(): { "amount": "12.50", "currency": "USD" },
                fld_qty.clone(): 4,
                fld_secret.clone(): "99.95"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create record failed: {rec_body}");

    // 3. Verify GET /formulas/catalog returns full bilingual catalog across all 8 categories
    let (st, _, cat_body) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/formulas/catalog"),
        Some(&viewer_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "catalog failed: {cat_body}");
    let funcs = cat_body["functions"].as_array().expect("functions array");
    assert!(
        funcs.len() >= 35,
        "expected full function library, got {}",
        funcs.len()
    );
    let mut categories = HashSet::new();
    for f in funcs {
        assert!(!f["name"].as_str().unwrap_or("").is_empty());
        assert!(!f["signature"].as_str().unwrap_or("").is_empty());
        assert!(f["min_args"].is_u64());
        assert!(f.get("max_args").is_some());
        assert!(
            !f["summary_zh"].as_str().unwrap_or("").is_empty(),
            "missing summary_zh on {f}"
        );
        assert!(
            !f["summary_en"].as_str().unwrap_or("").is_empty(),
            "missing summary_en on {f}"
        );
        assert!(
            !f["example"].as_str().unwrap_or("").is_empty(),
            "missing example on {f}"
        );
        categories.insert(f["category"].as_str().unwrap().to_owned());
    }
    for required_cat in [
        "arithmetic",
        "logic",
        "conditional",
        "text",
        "date",
        "rounding",
        "null",
        "relation",
    ] {
        assert!(
            categories.contains(required_cat),
            "missing category {required_cat} in {categories:?}"
        );
    }

    // 4. Reject invalid inline formula at field creation time with 422 (and zero DB writes)
    let (st, _, bad_inline) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "BadFormula",
            "field_type": "formula",
            "config": { "expression": "BOGUS_FN({Price})" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid inline formula must return 422: {bad_inline}"
    );
    assert_eq!(bad_inline["error"]["code"], "formula.unknown_function");

    // Verify BadFormula was NOT persisted
    let (st, _, tbl_after_bad) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !tbl_after_bad["table"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "BadFormula"),
        "failed inline formula creation must not create a field"
    );

    // 5. Create formula field `Total` (initially empty), verify GET returns null, then PUT `{Price} * {Qty}`
    let fld_total = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({
            "name": "Total",
            "field_type": "formula"
        }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // Formula fields are readonly on record writes
    let (st, _, ro_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/records"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "values": {
                fld_a_title.clone(): "ShouldFail",
                fld_total.clone(): "123"
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "manual write to formula field must be rejected: {ro_err}"
    );

    let (st, _, empty_def) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_total}/formula"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(empty_def["formula"].is_null());

    // Validate before save (with bounded preview)
    let (st, _, val_ok) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/formulas/validate"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "expression": "{Price} * {Qty}",
            "field_uid": fld_total
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "validate failed: {val_ok}");
    assert_eq!(val_ok["valid"], true);
    assert_eq!(
        val_ok["canonical_expression"],
        format!("({{{fld_price}}} * {{{fld_qty}}})")
    );
    assert_eq!(val_ok["display_expression"], "({Price} * {Qty})");
    assert_eq!(val_ok["inferred_type"], "currency");
    assert!(val_ok["error"].is_null());
    assert!(val_ok["cycle_path"].is_null());
    assert!(val_ok["cycle_path_display"].is_null());
    assert_eq!(val_ok["preview"]["amount"], "50.00");
    assert_eq!(val_ok["preview"]["currency"], "USD");

    // Viewer validating a formula over sensitive column MUST NOT leak sensitive value in preview!
    let (st, _, sens_preview) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/formulas/validate"),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        Some(json!({
            "expression": "IFERROR({SecretMargin} * 2, 0)"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "sensitive validate failed: {sens_preview}"
    );
    assert_eq!(sens_preview["valid"], true);
    assert_eq!(
        sens_preview["preview"],
        json!({ "redacted": true }),
        "viewer preview must redact sensitive columns"
    );

    // Viewer gets 403 Forbidden on PUT .../formula
    let (st, _, viewer_put) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_total}/formula"),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        Some(json!({ "expression": "{Price} * {Qty}" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "viewer must get 403 on PUT formula: {viewer_put}"
    );

    // Owner saves `{Price} * {Qty}` -> 200 OK
    let (st, _, saved_total) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_total}/formula"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "expression": "{Price} * {Qty}" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "save Total formula failed: {saved_total}"
    );
    let canonical_total = format!("({{{fld_price}}} * {{{fld_qty}}})");
    assert_eq!(saved_total["formula"]["field_uid"], fld_total);
    assert_eq!(
        saved_total["formula"]["canonical_expression"],
        canonical_total
    );
    assert_eq!(
        saved_total["formula"]["display_expression"],
        "({Price} * {Qty})"
    );
    assert_eq!(saved_total["formula"]["return_type"], "currency");
    assert!(
        !saved_total["formula"]["ast_json"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert!(saved_total["formula"]["updated_at_ms"].as_i64().unwrap() > 0);
    assert_eq!(
        saved_total["formula"]["dependencies"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // T064 check: Price delete-preview must list Total formula as dependent
    let (st, _, del_prev) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_price}/delete-preview"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete preview failed: {del_prev}");
    let dep_list = del_prev["preview"]["dependencies"].as_array().unwrap();
    assert!(
        dep_list
            .iter()
            .any(|d| d["consumer_kind"] == "formula" && d["consumer_uid"] == fld_total),
        "expected formula dependency in T064 delete preview: {del_prev}"
    );

    // 6. Rename `Price` -> `"Unit Price"` -> GET .../formula dynamically renders `{Unit Price}`
    //    while canonical_expression preserves `{fld_price}`, AND canonical re-validates cleanly!
    let (st, _, rename_res) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_price}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "Unit Price" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename Price failed: {rename_res}");

    let (st, _, after_rename) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_total}/formula"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        after_rename["formula"]["canonical_expression"], canonical_total,
        "canonical_expression must preserve stable field UID after rename"
    );
    assert_eq!(
        after_rename["formula"]["display_expression"], "({Unit Price} * {Qty})",
        "display_expression must dynamically reflect renamed field"
    );
    let deps_after_rename = after_rename["formula"]["dependencies"].as_array().unwrap();
    assert!(
        deps_after_rename
            .iter()
            .any(|d| d["field_uid"] == fld_price && d["field_name"] == "Unit Price"),
        "dependency metadata must reflect renamed field: {after_rename}"
    );

    // Re-validate canonical expression cleanly after rename
    let (st, _, reval) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/formulas/validate"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "expression": canonical_total,
            "field_uid": fld_total
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reval["valid"], true);
    assert_eq!(reval["display_expression"], "({Unit Price} * {Qty})");
    assert_eq!(reval["preview"]["amount"], "50.00");

    // 7. Syntax / unknown function / wrong arity diagnostics with exact line & col + zh/en
    //    AND PUT rejects with 422 WITHOUT overwriting previous valid formula!
    let error_cases = [
        (
            "{Unit Price} +\n  UNKNOWN_FN(1)",
            "formula.unknown_function",
            2usize,
            3usize,
        ),
        ("ROUND({Qty})", "formula.arity_too_few", 1usize, 1usize),
        (
            "ROUND({Qty}, 2, 3)",
            "formula.arity_too_many",
            1usize,
            1usize,
        ),
        ("1 + * 2", "formula.unexpected_token", 1usize, 5usize),
    ];
    for (expr, expected_code, exp_line, exp_col) in error_cases {
        let (st, _, v_err) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/formulas/validate"),
            Some(&owner_ck),
            Some(&owner_csrf),
            Some(json!({ "expression": expr, "field_uid": fld_total })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "validate err case failed: {v_err}");
        assert_eq!(v_err["valid"], false, "expected valid=false for {expr}");
        assert_eq!(
            v_err["error"]["code"], expected_code,
            "wrong code for {expr}: {v_err}"
        );
        assert_eq!(
            v_err["error"]["line"], exp_line,
            "wrong line for {expr}: {v_err}"
        );
        assert_eq!(
            v_err["error"]["col"], exp_col,
            "wrong col for {expr}: {v_err}"
        );
        assert!(
            !v_err["error"]["message_zh"]
                .as_str()
                .unwrap_or("")
                .is_empty()
        );
        assert!(
            !v_err["error"]["message_en"]
                .as_str()
                .unwrap_or("")
                .is_empty()
        );

        let (st, _, put_err) = send_json(
            &app,
            "PUT",
            &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_total}/formula"),
            Some(&owner_ck),
            Some(&owner_csrf),
            Some(json!({ "expression": expr })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::UNPROCESSABLE_ENTITY,
            "PUT must return 422 for {expr}: {put_err}"
        );
        assert_eq!(put_err["error"]["code"], expected_code);
        assert_eq!(put_err["error"]["line"], exp_line);
        assert_eq!(put_err["error"]["col"], exp_col);
    }

    // Confirm previous valid Total formula was NOT overwritten!
    let (st, _, still_valid) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_total}/formula"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        still_valid["formula"]["canonical_expression"],
        canonical_total
    );

    // 8. Same-table cycle (F1 -> F2 -> F1)
    let fld_f1 = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({ "name": "F1", "field_type": "formula" }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_f2 = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({ "name": "F2", "field_type": "formula" }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // Save F1 = {F2} + 1 (acyclic so far)
    let (st, _, f1_saved) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_f1}/formula"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "expression": "{F2} + 1" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "save F1 failed: {f1_saved}");

    // Validate F2 = {F1} + 1 -> cycle F2 -> F1 -> F2!
    let (st, _, same_cyc_val) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/formulas/validate"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "expression": "{F1} + 1", "field_uid": fld_f2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(same_cyc_val["valid"], false);
    assert_eq!(same_cyc_val["cycle_path"], json!([fld_f2, fld_f1, fld_f2]));
    assert_eq!(
        same_cyc_val["cycle_path_display"],
        "TableA.F2 -> TableA.F1 -> TableA.F2"
    );

    // PUT F2 = {F1} + 1 -> 422 with cycle_path & ZERO DB writes!
    let (st, _, same_cyc_put) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_f2}/formula"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "expression": "{F1} + 1" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::UNPROCESSABLE_ENTITY,
        "same-table cycle PUT must return 422: {same_cyc_put}"
    );
    assert_eq!(same_cyc_put["cycle_path"], json!([fld_f2, fld_f1, fld_f2]));
    assert_eq!(
        same_cyc_put["cycle_path_display"],
        "TableA.F2 -> TableA.F1 -> TableA.F2"
    );

    // Verify F2 was NOT written to tbl_formula_defs
    let (st, _, f2_get) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_f2}/formula"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        f2_get["formula"].is_null(),
        "cyclic F2 must not be persisted"
    );

    // 9. Cross-table cycle: TableA.FA -> Relation -> TableB.FB -> Relation -> TableA.FA
    let (st, _, tbl_b_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "TableB",
            "fields": [{ "name": "Name", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create TableB failed: {tbl_b_body}"
    );
    let tbl_b = tbl_b_body["table"]["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Create bidirectional relation TableA.RelB <-> TableB.RelA
    let (st, _, rel_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "RelB",
            "target_table_uid": tbl_b,
            "cardinality": "one_to_many",
            "is_bidirectional": true,
            "inverse_field_name": "RelA"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create relation failed: {rel_body}"
    );

    let fld_fa = add_field(
        &app,
        &prj_uid,
        &tbl_a,
        json!({ "name": "FA", "field_type": "formula" }),
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let fld_fb = add_field(
        &app,
        &prj_uid,
        &tbl_b,
        json!({ "name": "FB", "field_type": "formula" }),
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // Save TableA.FA = REL_SUM({RelB}, "<fld_fb>")
    let (st, _, fa_saved) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_fa}/formula"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "expression": format!("REL_SUM({{RelB}}, \"{fld_fb}\")") })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "save TableA.FA failed: {fa_saved}");
    assert!(
        fa_saved["formula"]["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["field_uid"] == fld_fb && d["table_uid"] == tbl_b),
        "FA dependencies must include cross-table FB: {fa_saved}"
    );

    // Validate TableB.FB = REL_SUM({RelA}, "<fld_fa>") -> cross-table cycle detected!
    let (st, _, x_cyc_val) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_b}/formulas/validate"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "expression": format!("REL_SUM({{RelA}}, \"{fld_fa}\")"),
            "field_uid": fld_fb
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "cross-table validate failed: {x_cyc_val}"
    );
    assert_eq!(x_cyc_val["valid"], false);
    assert_eq!(x_cyc_val["cycle_path"], json!([fld_fb, fld_fa, fld_fb]));
    assert_eq!(
        x_cyc_val["cycle_path_display"],
        "TableB.FB -> TableA.FA -> TableB.FB"
    );

    // PUT TableB.FB -> 422 Unprocessable Entity and ZERO DB writes!
    let (st, _, x_cyc_put) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_b}/fields/{fld_fb}/formula"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "expression": format!("REL_SUM({{RelA}}, \"{fld_fa}\")") })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::UNPROCESSABLE_ENTITY,
        "cross-table cycle PUT must return 422: {x_cyc_put}"
    );
    assert_eq!(x_cyc_put["cycle_path"], json!([fld_fb, fld_fa, fld_fb]));
    assert_eq!(
        x_cyc_put["cycle_path_display"],
        "TableB.FB -> TableA.FA -> TableB.FB"
    );

    let (st, _, fb_get) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_b}/fields/{fld_fb}/formula"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        fb_get["formula"].is_null(),
        "cyclic cross-table FB must not be persisted"
    );

    // 10. Bonus: Create inline formula field via POST /fields with valid expression -> atomic 201 + GET returns formula
    let (st, _, inline_ok) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "DoubleQty",
            "field_type": "formula",
            "config": { "expression": "{Qty} * 2" }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "inline valid formula field creation failed: {inline_ok}"
    );
    let fld_double = inline_ok["field"]["field_uid"].as_str().unwrap().to_owned();

    let (st, _, dbl_get) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_uid}/tables/{tbl_a}/fields/{fld_double}/formula"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        dbl_get["formula"]["canonical_expression"],
        format!("({{{fld_qty}}} * 2)")
    );
    assert_eq!(dbl_get["formula"]["display_expression"], "({Qty} * 2)");
    assert_eq!(dbl_get["formula"]["return_type"], "number");
}
