//! T078 integration tests: Full formula function library across ALL 8 categories
//! (Arithmetic, Logic, Conditional, Text, Date, Rounding, Null, Relation), every
//! documented `function_catalog()` example, strict `0` / `""` / `Null` / `Error` / `Redacted`
//! semantics, exact `Decimal128` currency arithmetic, cross-currency guard,
//! sensitive-column taint propagation & channel omission (`export`/`agent`),
//! chained same-table formulas (topological evaluation), formula-over-rollup,
//! and live record materialization across all read/write/query/detail endpoints.

#![recursion_limit = "256"]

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

struct TestCtx {
    app: axum::Router,
    _services: Arc<AppServices>,
    _tmp: TempDirGuard,
    owner_ck: String,
    owner_csrf: String,
    viewer_ck: String,
    viewer_csrf: String,
    prj_uid: String,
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

async fn bootstrap_ctx(tag: &str) -> TestCtx {
    let tmp = TempDirGuard::new(tag);
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let init_tok = format!("init-tok-{tag}");
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some(&init_tok), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    let app = build_router_with_state(state);

    let owner_name = format!("owner_{tag}");
    let viewer_name = format!("viewer_{tag}");
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": init_tok,
            "team_name": "Nookrel T078 Team",
            "admin_username": owner_name,
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (owner_ck, owner_csrf) = login_user(&app, &owner_name).await;

    let (st, _, viewer_user) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "username": viewer_name, "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create viewer failed: {viewer_user}"
    );
    let viewer_uid = viewer_user["user_uid"].as_str().unwrap().to_owned();
    let (viewer_ck, viewer_csrf) = login_user(&app, &viewer_name).await;

    let (st, _, prj_body) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "T078 Formula Engine Workspace" })),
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

    TestCtx {
        app,
        _services: services,
        _tmp: tmp,
        owner_ck,
        owner_csrf,
        viewer_ck,
        viewer_csrf,
        prj_uid,
    }
}

impl TestCtx {
    async fn create_table(&self, name: &str, primary_name: &str) -> (String, String) {
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!("/api/v1/projects/{}/tables", self.prj_uid),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({
                "name": name,
                "fields": [{ "name": primary_name, "field_type": "text", "is_primary": true }]
            })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CREATED,
            "create_table {name} failed: {body}"
        );
        (
            body["table"]["table_uid"].as_str().unwrap().to_owned(),
            body["table"]["primary_field_uid"]
                .as_str()
                .unwrap()
                .to_owned(),
        )
    }

    async fn add_field(&self, table_uid: &str, payload: Value) -> String {
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/fields",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(payload),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "add_field failed: {body}");
        body["field"]["field_uid"].as_str().unwrap().to_owned()
    }

    async fn create_record(&self, table_uid: &str, values: Value) -> Value {
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/records",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({ "values": values })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create_record failed: {body}");
        body["record"].clone()
    }

    async fn put_formula(&self, table_uid: &str, field_uid: &str, expression: &str) -> Value {
        let (st, _, body) = send_json(
            &self.app,
            "PUT",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/fields/{field_uid}/formula",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({ "expression": expression })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "PUT formula `{expression}` failed: {body}"
        );
        body
    }

    async fn validate_formula(
        &self,
        table_uid: &str,
        field_uid: Option<&str>,
        expression: &str,
        as_viewer: bool,
    ) -> Value {
        let (ck, csrf) = if as_viewer {
            (&self.viewer_ck, &self.viewer_csrf)
        } else {
            (&self.owner_ck, &self.owner_csrf)
        };
        let mut payload = json!({ "expression": expression });
        if let Some(fuid) = field_uid {
            payload["field_uid"] = json!(fuid);
        }
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/formulas/validate",
                self.prj_uid
            ),
            Some(ck),
            Some(csrf),
            Some(payload),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "validate formula `{expression}` failed: {body}"
        );
        body
    }

    async fn list_records(&self, table_uid: &str, as_viewer: bool) -> (String, Value) {
        let ck = if as_viewer {
            &self.viewer_ck
        } else {
            &self.owner_ck
        };
        let (st, _, raw, body) = send_json_raw(
            &self.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/records",
                self.prj_uid
            ),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "list_records failed: {body}");
        (raw, body["records"].clone())
    }

    /// Save `expression` on `probe_fuid`, validate it via `POST /formulas/validate`, and
    /// return the materialized JSON value on `record_uid` from `GET /records`.
    async fn eval_probe(
        &self,
        table_uid: &str,
        probe_fuid: &str,
        record_uid: &str,
        expression: &str,
        as_viewer: bool,
    ) -> Value {
        let val_res = self
            .validate_formula(table_uid, Some(probe_fuid), expression, as_viewer)
            .await;
        assert_eq!(
            val_res["valid"], true,
            "expected valid formula `{expression}`, got: {val_res}"
        );
        self.put_formula(table_uid, probe_fuid, expression).await;
        let (_, records) = self.list_records(table_uid, as_viewer).await;
        let rec = find_record(&records, record_uid);
        rec["values"][probe_fuid].clone()
    }
}

fn find_record<'a>(records: &'a Value, record_uid: &str) -> &'a Value {
    records
        .as_array()
        .expect("records array")
        .iter()
        .find(|r| r["record_uid"].as_str() == Some(record_uid))
        .unwrap_or_else(|| panic!("record {record_uid} not found in {records}"))
}

fn assert_error_cell(cell: &Value, expected_code: &str, context: &str) {
    assert_eq!(
        cell["__error"],
        json!(true),
        "expected __error cell for {context}, got: {cell}"
    );
    assert_eq!(
        cell["code"],
        json!(expected_code),
        "wrong error code for {context}, got: {cell}"
    );
    assert!(
        !cell["message"].as_str().unwrap_or("").is_empty(),
        "expected non-empty error message for {context}, got: {cell}"
    );
}

fn sensitive_owner_only_policy() -> Value {
    json!({
        "enabled": true,
        "classification": "confidential",
        "allow_view_roles": ["project_admin", "team_owner"],
        "allow_edit_roles": ["project_admin", "team_owner"],
        "allow_export_roles": ["team_owner"],
        "allow_outbound": false,
        "allow_model": false,
        "allow_agent": false
    })
}

#[tokio::test]
async fn t078_all_8_categories_catalog_examples_and_edge_contrast() {
    let ctx = bootstrap_ctx("t078a").await;

    // 1. Create main `ProbeTable` with all fields referenced by function_catalog() examples
    //    plus currency, zero, empty string, and sensitive fields.
    let (tbl_main, fld_name) = ctx.create_table("ProbeTable", "名称").await;

    let fld_unit_price = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "单价", "field_type": "decimal", "config": { "scale": 2 } }),
        )
        .await;
    let fld_qty = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "数量", "field_type": "integer" }),
        )
        .await;
    let fld_status = ctx
        .add_field(&tbl_main, json!({ "name": "状态", "field_type": "text" }))
        .await;
    let fld_priority = ctx
        .add_field(&tbl_main, json!({ "name": "优先级", "field_type": "text" }))
        .await;
    let fld_overdue = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "逾期", "field_type": "checkbox" }),
        )
        .await;
    let fld_archived = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "已归档", "field_type": "checkbox" }),
        )
        .await;
    let fld_monthly_fee = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "月费", "field_type": "decimal", "config": { "scale": 2 } }),
        )
        .await;
    let fld_period = ctx
        .add_field(&tbl_main, json!({ "name": "周期", "field_type": "text" }))
        .await;
    let fld_alias = ctx
        .add_field(&tbl_main, json!({ "name": "别名", "field_type": "text" }))
        .await;
    let fld_total_amt = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "总额", "field_type": "decimal", "config": { "scale": 2 } }),
        )
        .await;
    let fld_vendor_txt = ctx
        .add_field(&tbl_main, json!({ "name": "供应商", "field_type": "text" }))
        .await;
    let fld_asset_name = ctx
        .add_field(&tbl_main, json!({ "name": "资产名", "field_type": "text" }))
        .await;
    let fld_hostname = ctx
        .add_field(&tbl_main, json!({ "name": "主机名", "field_type": "text" }))
        .await;
    let fld_due = ctx
        .add_field(&tbl_main, json!({ "name": "到期日", "field_type": "date" }))
        .await;
    let fld_note = ctx
        .add_field(&tbl_main, json!({ "name": "备注", "field_type": "text" }))
        .await;
    let fld_hidden = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "隐藏", "field_type": "checkbox" }),
        )
        .await;
    let fld_usd_a = ctx
        .add_field(
            &tbl_main,
            json!({
                "name": "UsdA",
                "field_type": "currency",
                "config": { "default_currency": "USD", "scale": 2 }
            }),
        )
        .await;
    let fld_usd_b = ctx
        .add_field(
            &tbl_main,
            json!({
                "name": "UsdB",
                "field_type": "currency",
                "config": { "default_currency": "USD", "scale": 2 }
            }),
        )
        .await;
    let fld_cny = ctx
        .add_field(
            &tbl_main,
            json!({
                "name": "CnyAmt",
                "field_type": "currency",
                "config": { "default_currency": "CNY", "scale": 2 }
            }),
        )
        .await;
    let fld_zero = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "ZeroNum", "field_type": "integer" }),
        )
        .await;
    let fld_empty_str = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "EmptyStr", "field_type": "text" }),
        )
        .await;
    let fld_secret = ctx
        .add_field(
            &tbl_main,
            json!({
                "name": "Secret",
                "field_type": "decimal",
                "config": {
                    "scale": 2,
                    "sensitive_policy": sensitive_owner_only_policy()
                }
            }),
        )
        .await;
    let fld_probe = ctx
        .add_field(
            &tbl_main,
            json!({ "name": "Probe", "field_type": "formula" }),
        )
        .await;

    // Seed Row 1 (normal values matching catalog examples) & Row 2 (zero qty for IFERROR example)
    let rec1 = ctx
        .create_record(
            &tbl_main,
            json!({
                fld_name.clone(): "主服务器",
                fld_unit_price.clone(): "30",
                fld_qty.clone(): 2,
                fld_status.clone(): "启用",
                fld_priority.clone(): "高",
                fld_overdue.clone(): false,
                fld_archived.clone(): false,
                fld_monthly_fee.clone(): "50",
                fld_period.clone(): "年",
                fld_total_amt.clone(): "100",
                fld_vendor_txt.clone(): "Alpha",
                fld_asset_name.clone(): "VPS-1",
                fld_hostname.clone(): "web-prod-01",
                fld_due.clone(): "2026-12-14",
                fld_hidden.clone(): true,
                fld_usd_a.clone(): { "amount": "0.10", "currency": "USD" },
                fld_usd_b.clone(): { "amount": "0.20", "currency": "USD" },
                fld_cny.clone(): { "amount": "5.00", "currency": "CNY" },
                fld_zero.clone(): 0,
                fld_empty_str.clone(): "",
                fld_secret.clone(): "777.88"
            }),
        )
        .await;
    let rec1_uid = rec1["record_uid"].as_str().unwrap().to_owned();

    let rec2 = ctx
        .create_record(
            &tbl_main,
            json!({
                fld_name.clone(): "零数量行",
                fld_qty.clone(): 0,
                fld_total_amt.clone(): "100",
                fld_alias.clone(): "备用别名",
                fld_note.clone(): "非空备注"
            }),
        )
        .await;
    let rec2_uid = rec2["record_uid"].as_str().unwrap().to_owned();

    // 2. Fetch live function catalog and track EVERY function name we verify
    let (st, _, cat_body) = send_json(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_main}/formulas/catalog",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let catalog_entries = cat_body["functions"].as_array().unwrap().clone();
    let expected_catalog_names: HashSet<String> = catalog_entries
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_owned())
        .collect();
    let mut tested_catalog_names: HashSet<String> = HashSet::new();

    // Helper closure to look up exact catalog example_formula for a function name
    let cat_example = |fn_name: &str| -> String {
        catalog_entries
            .iter()
            .find(|e| e["name"].as_str() == Some(fn_name))
            .unwrap_or_else(|| panic!("missing catalog entry {fn_name}"))["example_formula"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    // =========================================================================
    // CATEGORY 1: ARITHMETIC (+, -, *, /, %, unary -, SUM, ABS, MOD, POW)
    // =========================================================================
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("SUM"), false)
            .await,
        json!("40")
    );
    tested_catalog_names.insert("SUM".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("ABS"), false)
            .await,
        json!("12.5")
    );
    tested_catalog_names.insert("ABS".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("MOD"), false)
            .await,
        json!("1")
    );
    tested_catalog_names.insert("MOD".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("POW"), false)
            .await,
        json!("8")
    );
    tested_catalog_names.insert("POW".to_owned());

    // Exact decimal math (no IEEE-754 float drift)
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "0.1 + 0.2 == 0.3", false)
            .await,
        json!(true)
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "0.10 + 0.20", false)
            .await,
        json!("0.3")
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "{UsdA} + {UsdB}", false)
            .await,
        json!({ "amount": "0.30", "currency": "USD" })
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "SUM({UsdA}, BLANK(), {UsdB})",
            false
        )
        .await,
        json!({ "amount": "0.30", "currency": "USD" })
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "-{单价}", false)
            .await,
        json!("-30")
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "POW(2, -3)", false)
            .await,
        json!("0.125")
    );

    // Arithmetic error/edge contrasts
    let div0 = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "1 / 0", false)
        .await;
    assert_error_cell(&div0, "formula.div_by_zero", "1 / 0");
    assert_ne!(div0, json!("0"), "division by zero must NEVER coerce to 0");

    let mod0 = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "MOD(5, 0)", false)
        .await;
    assert_error_cell(&mod0, "formula.div_by_zero", "MOD(5, 0)");

    let pow_ovf = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "POW(2, 50)", false)
        .await;
    assert_error_cell(&pow_ovf, "formula.overflow", "POW(2, 50)");

    let pow_zero_neg = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "POW(0, -1)", false)
        .await;
    assert_error_cell(&pow_zero_neg, "formula.div_by_zero", "POW(0, -1)");

    let mixed_ccy = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "{UsdA} + {CnyAmt}", false)
        .await;
    assert_error_cell(&mixed_ccy, "currency.mixed_without_fx", "USD + CNY");

    let sum_err = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "SUM(10, 1 / 0)", false)
        .await;
    assert_error_cell(&sum_err, "formula.div_by_zero", "SUM must not ignore Error");

    let sum_redacted = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "SUM(10, {Secret})", true)
        .await;
    assert_eq!(
        sum_redacted,
        json!({ "__redacted": true, "reason": "sensitive_source" }),
        "SUM must never ignore Redacted"
    );

    // =========================================================================
    // CATEGORY 2: LOGIC (AND, OR, NOT, ==, !=, <, <=, >, >=)
    // =========================================================================
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("AND"), false)
            .await,
        json!(true)
    );
    tested_catalog_names.insert("AND".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("OR"), false)
            .await,
        json!(true)
    );
    tested_catalog_names.insert("OR".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("NOT"), false)
            .await,
        json!(true)
    );
    tested_catalog_names.insert("NOT".to_owned());

    // Strict value domain equality: 0 != "", 0 != BLANK(), "" != BLANK(), BLANK() == BLANK()
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "0 == \"\"", false)
            .await,
        json!(false)
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "0 == BLANK()", false)
            .await,
        json!(false)
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "\"\" == BLANK()", false)
            .await,
        json!(false)
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "BLANK() == BLANK()",
            false
        )
        .await,
        json!(true)
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "{ZeroNum} != {EmptyStr}",
            false
        )
        .await,
        json!(true)
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "AND(3 < 5, 5 <= 5, 6 > 5, 5 >= 5)",
            false
        )
        .await,
        json!(true)
    );

    // Logic error contrasts
    let logic_err = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "AND(1, TRUE)", false)
        .await;
    assert_error_cell(&logic_err, "formula.type_error", "AND(1, TRUE)");

    let cmp_err = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "{UsdA} < {CnyAmt}", false)
        .await;
    assert_error_cell(&cmp_err, "currency.mixed_without_fx", "USD < CNY");

    // =========================================================================
    // CATEGORY 3: CONDITIONAL (IF, SWITCH, COALESCE, IFERROR)
    // =========================================================================
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("IF"), false)
            .await,
        json!("低")
    );
    tested_catalog_names.insert("IF".to_owned());

    // Short-circuit IF must NOT evaluate 1 / 0
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "IF(TRUE, 42, 1 / 0)",
            false
        )
        .await,
        json!("42")
    );

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("SWITCH"),
            false
        )
        .await,
        json!("12")
    );
    tested_catalog_names.insert("SWITCH".to_owned());

    // SWITCH default + no-match -> Null
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "SWITCH(\"季\", \"月\", 1, \"年\", 12, 0)",
            false
        )
        .await,
        json!("0")
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "SWITCH(\"季\", \"月\", 1, \"年\", 12)",
            false
        )
        .await,
        Value::Null
    );

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("COALESCE"),
            false
        )
        .await,
        json!("主服务器")
    );
    tested_catalog_names.insert("COALESCE".to_owned());

    // COALESCE skips Null ONLY — NEVER skips 0, "", or FALSE
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "COALESCE(BLANK(), 0, 99)",
            false
        )
        .await,
        json!("0")
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "COALESCE(BLANK(), \"\", \"x\")",
            false
        )
        .await,
        json!("")
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "COALESCE(BLANK(), FALSE, TRUE)",
            false
        )
        .await,
        json!(false)
    );

    // IFERROR catalog example on Row 2 where 数量 = 0
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec2_uid,
            &cat_example("IFERROR"),
            false
        )
        .await,
        json!("0")
    );
    tested_catalog_names.insert("IFERROR".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "IFERROR(1 / 0, 99)",
            false
        )
        .await,
        json!("99")
    );

    // CRITICAL SECURITY CHECK: IFERROR({Secret}, 99) MUST NOT return 99 for unauthorized viewer!
    // Must return `{ "__redacted": true, "reason": "sensitive_source" }` on view, and be
    // COMPLETELY OMITTED on channel=export and channel=agent!
    let viewer_iferr = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "IFERROR({Secret}, 99)",
            true,
        )
        .await;
    assert_eq!(
        viewer_iferr,
        json!({ "__redacted": true, "reason": "sensitive_source" }),
        "IFERROR must NEVER swallow Redacted into fallback 99"
    );
    for ch in ["export", "agent"] {
        let (st, _, raw_ch, ch_body) = send_json_raw(
            &ctx.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{tbl_main}/records/channel-view?channel={ch}",
                ctx.prj_uid
            ),
            Some(&ctx.viewer_ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "channel-view {ch} failed: {raw_ch}");
        assert!(
            !raw_ch.contains("777.88"),
            "sensitive value leaked in channel={ch}: {raw_ch}"
        );
        let ch_rec = find_record(&ch_body["records"], &rec1_uid);
        assert!(
            ch_rec["values"].get(&fld_probe).is_none(),
            "redacted formula key must be COMPLETELY OMITTED on channel={ch}: {ch_rec}"
        );
    }

    // Conditional error contrast
    let if_err = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "IF(123, 1, 2)", false)
        .await;
    assert_error_cell(&if_err, "formula.type_error", "IF(123, 1, 2)");

    // =========================================================================
    // CATEGORY 4: TEXT (CONCAT, LEN, LEFT, RIGHT, MID, UPPER, LOWER, TRIM, CONTAINS, REPLACE)
    // =========================================================================
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("CONCAT"),
            false
        )
        .await,
        json!("Alpha - VPS-1")
    );
    tested_catalog_names.insert("CONCAT".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("LEN"), false)
            .await,
        json!("4")
    );
    tested_catalog_names.insert("LEN".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("LEFT"),
            false
        )
        .await,
        json!("NOOK")
    );
    tested_catalog_names.insert("LEFT".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("RIGHT"),
            false
        )
        .await,
        json!("REL")
    );
    tested_catalog_names.insert("RIGHT".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("MID"), false)
            .await,
        json!("OOK")
    );
    tested_catalog_names.insert("MID".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("UPPER"),
            false
        )
        .await,
        json!("USD")
    );
    tested_catalog_names.insert("UPPER".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("LOWER"),
            false
        )
        .await,
        json!("usd")
    );
    tested_catalog_names.insert("LOWER".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("TRIM"),
            false
        )
        .await,
        json!("abc")
    );
    tested_catalog_names.insert("TRIM".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("CONTAINS"),
            false
        )
        .await,
        json!(true)
    );
    tested_catalog_names.insert("CONTAINS".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("REPLACE"),
            false
        )
        .await,
        json!("a_b_c")
    );
    tested_catalog_names.insert("REPLACE".to_owned());

    // Text edge/error contrasts (invalid 1-based start, negative count, wrong type, sensitive taint)
    let mid_bad_start = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "MID(\"NOOKREL\", 0, 2)",
            false,
        )
        .await;
    assert_error_cell(&mid_bad_start, "formula.invalid_arg", "MID start=0");

    let mid_neg_count = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "MID(\"NOOKREL\", 2, -1)",
            false,
        )
        .await;
    assert_error_cell(&mid_neg_count, "formula.invalid_arg", "MID count=-1");

    let left_neg = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "LEFT(\"NOOKREL\", -2)",
            false,
        )
        .await;
    assert_error_cell(&left_neg, "formula.invalid_arg", "LEFT count=-2");

    let right_neg = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "RIGHT(\"NOOKREL\", -1)",
            false,
        )
        .await;
    assert_error_cell(&right_neg, "formula.invalid_arg", "RIGHT count=-1");

    let concat_redacted = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "CONCAT(\"s=\", {Secret})",
            true,
        )
        .await;
    assert_eq!(
        concat_redacted,
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );

    // =========================================================================
    // CATEGORY 5: DATE (TODAY, NOW, YEAR, MONTH, DAY, DATE_ADD, DATE_DIFF, FORMAT_DATE)
    // =========================================================================
    let today_val = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("TODAY"),
            false,
        )
        .await;
    let today_str = today_val
        .as_str()
        .expect("TODAY() must return ISO date string");
    assert_eq!(today_str.len(), 10, "expected YYYY-MM-DD, got {today_str}");
    assert_eq!(&today_str[4..5], "-");
    assert_eq!(&today_str[7..8], "-");
    tested_catalog_names.insert("TODAY".to_owned());

    let now_val = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("NOW"), false)
        .await;
    let now_str = now_val.as_str().expect("NOW() must return RFC3339 string");
    assert!(
        now_str.contains('T') && now_str.ends_with('Z'),
        "expected RFC3339 UTC timestamp, got {now_str}"
    );
    tested_catalog_names.insert("NOW".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("YEAR"),
            false
        )
        .await,
        json!("2026")
    );
    tested_catalog_names.insert("YEAR".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("MONTH"),
            false
        )
        .await,
        json!("12")
    );
    tested_catalog_names.insert("MONTH".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, &cat_example("DAY"), false)
            .await,
        json!("14")
    );
    tested_catalog_names.insert("DAY".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("DATE_ADD"),
            false
        )
        .await,
        json!("2026-12-21")
    );
    tested_catalog_names.insert("DATE_ADD".to_owned());

    // Month-end clamping: 2026-01-31 + 1 month == 2026-02-28
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "DATE_ADD(\"2026-01-31\", 1, \"month\")",
            false
        )
        .await,
        json!("2026-02-28")
    );

    // DATE_DIFF catalog example + deterministic day/week/month/year
    let diff_cat = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("DATE_DIFF"),
            false,
        )
        .await;
    assert!(
        diff_cat
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .is_some(),
        "DATE_DIFF catalog example must return integer string, got {diff_cat}"
    );
    tested_catalog_names.insert("DATE_DIFF".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "DATE_DIFF(\"2026-12-28\", \"2026-12-14\", \"week\")",
            false
        )
        .await,
        json!("2")
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "DATE_DIFF(\"2027-03-01\", \"2026-12-01\", \"month\")",
            false
        )
        .await,
        json!("3")
    );
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "DATE_DIFF(\"2028-01-01\", \"2026-01-01\", \"year\")",
            false
        )
        .await,
        json!("2")
    );

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("FORMAT_DATE"),
            false
        )
        .await,
        json!("2026-12")
    );
    tested_catalog_names.insert("FORMAT_DATE".to_owned());

    // Date error contrasts
    let bad_unit = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "DATE_ADD(\"2026-01-31\", 1, \"century\")",
            false,
        )
        .await;
    assert_error_cell(
        &bad_unit,
        "formula.invalid_date_op",
        "DATE_ADD invalid unit",
    );

    let bad_date = ctx
        .eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "DATE_DIFF(\"not-a-date\", \"2026-12-14\", \"day\")",
            false,
        )
        .await;
    assert_error_cell(&bad_date, "formula.type_error", "DATE_DIFF invalid date");

    // =========================================================================
    // CATEGORY 6: ROUNDING (ROUND, ROUNDUP, ROUNDDOWN, FLOOR, CEIL)
    // =========================================================================
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("ROUND"),
            false
        )
        .await,
        json!("3.15")
    );
    tested_catalog_names.insert("ROUND".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ROUND(-2.5, 0)", false)
            .await,
        json!("-3")
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ROUND(14.9, -1)", false)
            .await,
        json!("10")
    );

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("ROUNDUP"),
            false
        )
        .await,
        json!("3.15")
    );
    tested_catalog_names.insert("ROUNDUP".to_owned());
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "ROUNDUP(-3.141, 2)",
            false
        )
        .await,
        json!("-3.15")
    );

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("ROUNDDOWN"),
            false
        )
        .await,
        json!("3.14")
    );
    tested_catalog_names.insert("ROUNDDOWN".to_owned());
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            "ROUNDDOWN(-3.149, 2)",
            false
        )
        .await,
        json!("-3.14")
    );

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("FLOOR"),
            false
        )
        .await,
        json!("-3")
    );
    tested_catalog_names.insert("FLOOR".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("CEIL"),
            false
        )
        .await,
        json!("3")
    );
    tested_catalog_names.insert("CEIL".to_owned());
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "CEIL(-2.1)", false)
            .await,
        json!("-2")
    );

    // Rounding error contrast
    let round_err = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ROUND(\"abc\", 2)", false)
        .await;
    assert_error_cell(&round_err, "formula.type_error", "ROUND(\"abc\", 2)");

    // =========================================================================
    // CATEGORY 7: NULL (ISBLANK, BLANK)
    // =========================================================================
    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("ISBLANK"),
            false
        )
        .await,
        json!(true)
    );
    tested_catalog_names.insert("ISBLANK".to_owned());

    assert_eq!(
        ctx.eval_probe(
            &tbl_main,
            &fld_probe,
            &rec1_uid,
            &cat_example("BLANK"),
            false
        )
        .await,
        Value::Null
    );
    tested_catalog_names.insert("BLANK".to_owned());

    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ISBLANK(BLANK())", false)
            .await,
        json!(true)
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ISBLANK(0)", false)
            .await,
        json!(false)
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ISBLANK(\"\")", false)
            .await,
        json!(false)
    );
    assert_eq!(
        ctx.eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ISBLANK(FALSE)", false)
            .await,
        json!(false)
    );

    // ISBLANK({Secret}) for unauthorized viewer MUST return Redacted (never true/false!)
    let isblank_redacted = ctx
        .eval_probe(&tbl_main, &fld_probe, &rec1_uid, "ISBLANK({Secret})", true)
        .await;
    assert_eq!(
        isblank_redacted,
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );

    // =========================================================================
    // CATEGORY 8: RELATION (REL_COUNT, REL_SUM, REL_AVG, REL_MIN, REL_MAX, LOOKUP)
    // =========================================================================
    let (tbl_sup, fld_sup_name) = ctx.create_table("Suppliers", "供应商名").await;
    let (tbl_ast, fld_ast_name) = ctx.create_table("Assets", "资产名").await;
    let fld_ast_cost = ctx
        .add_field(
            &tbl_ast,
            json!({
                "name": "Cost",
                "field_type": "currency",
                "config": { "default_currency": "USD", "scale": 2 }
            }),
        )
        .await;
    let fld_ast_secret = ctx
        .add_field(
            &tbl_ast,
            json!({
                "name": "SecretCost",
                "field_type": "currency",
                "config": {
                    "default_currency": "USD",
                    "scale": 2,
                    "sensitive_policy": sensitive_owner_only_policy()
                }
            }),
        )
        .await;

    // Bidirectional relation: Suppliers.资产 (one_to_many) <-> Assets.供应商
    let (st, _, rel_body) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_sup}/relations",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "name": "资产",
            "target_table_uid": tbl_ast,
            "cardinality": "one_to_many",
            "is_bidirectional": true,
            "inverse_field_name": "供应商"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create relation failed: {rel_body}"
    );
    let fld_sup_assets = rel_body["source_field_uid"].as_str().unwrap().to_owned();

    let fld_sup_probe = ctx
        .add_field(
            &tbl_sup,
            json!({ "name": "SupProbe", "field_type": "formula" }),
        )
        .await;
    let fld_ast_probe = ctx
        .add_field(
            &tbl_ast,
            json!({ "name": "AstProbe", "field_type": "formula" }),
        )
        .await;

    // Seed 3 Suppliers: Alpha Cloud (2 USD assets: $30 & $50), EmptyVendor (0 assets), MixedVendor (USD + CNY)
    let sup_alpha = ctx
        .create_record(&tbl_sup, json!({ fld_sup_name.clone(): "Alpha Cloud" }))
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sup_empty = ctx
        .create_record(&tbl_sup, json!({ fld_sup_name.clone(): "EmptyVendor" }))
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sup_mixed = ctx
        .create_record(&tbl_sup, json!({ fld_sup_name.clone(): "MixedVendor" }))
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let ast_1 = ctx
        .create_record(
            &tbl_ast,
            json!({
                fld_ast_name.clone(): "VPS-1",
                fld_ast_cost.clone(): { "amount": "30.00", "currency": "USD" },
                fld_ast_secret.clone(): { "amount": "555.00", "currency": "USD" }
            }),
        )
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let ast_2 = ctx
        .create_record(
            &tbl_ast,
            json!({
                fld_ast_name.clone(): "VPS-2",
                fld_ast_cost.clone(): { "amount": "50.00", "currency": "USD" },
                fld_ast_secret.clone(): { "amount": "445.00", "currency": "USD" }
            }),
        )
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let ast_usd = ctx
        .create_record(
            &tbl_ast,
            json!({
                fld_ast_name.clone(): "Mixed-USD",
                fld_ast_cost.clone(): { "amount": "10.00", "currency": "USD" }
            }),
        )
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let ast_cny = ctx
        .create_record(
            &tbl_ast,
            json!({
                fld_ast_name.clone(): "Mixed-CNY",
                fld_ast_cost.clone(): { "amount": "5.00", "currency": "CNY" }
            }),
        )
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Link Alpha Cloud -> [ast_1, ast_2], MixedVendor -> [ast_usd, ast_cny]
    for (sup_uid, targets) in [
        (&sup_alpha, vec![&ast_1, &ast_2]),
        (&sup_mixed, vec![&ast_usd, &ast_cny]),
    ] {
        let (st, _, resp) = send_json(
            &ctx.app,
            "PUT",
            &format!(
                "/api/v1/projects/{}/tables/{tbl_sup}/records/{sup_uid}/relations/{fld_sup_assets}",
                ctx.prj_uid
            ),
            Some(&ctx.owner_ck),
            Some(&ctx.owner_csrf),
            Some(json!({ "target_record_uids": targets, "replace_existing": true })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "link assets failed: {resp}");
    }

    // REL_COUNT (catalog example verbatim!)
    assert_eq!(
        ctx.eval_probe(
            &tbl_sup,
            &fld_sup_probe,
            &sup_alpha,
            &cat_example("REL_COUNT"),
            false
        )
        .await,
        json!("2")
    );
    let (_, sup_recs) = ctx.list_records(&tbl_sup, false).await;
    assert_eq!(
        find_record(&sup_recs, &sup_empty)["values"][&fld_sup_probe],
        json!("0")
    );
    tested_catalog_names.insert("REL_COUNT".to_owned());

    // REL_SUM, REL_AVG, REL_MIN, REL_MAX (catalog examples with real target UID)
    let rel_sum_expr = cat_example("REL_SUM").replace("fld_cost", &fld_ast_cost);
    assert_eq!(
        ctx.eval_probe(&tbl_sup, &fld_sup_probe, &sup_alpha, &rel_sum_expr, false)
            .await,
        json!({ "amount": "80.00", "currency": "USD" })
    );
    let (_, sup_recs) = ctx.list_records(&tbl_sup, false).await;
    assert_eq!(
        find_record(&sup_recs, &sup_empty)["values"][&fld_sup_probe],
        json!("0")
    );
    assert_error_cell(
        &find_record(&sup_recs, &sup_mixed)["values"][&fld_sup_probe],
        "currency.mixed_without_fx",
        "REL_SUM mixed currency",
    );
    tested_catalog_names.insert("REL_SUM".to_owned());

    let rel_avg_expr = cat_example("REL_AVG").replace("fld_cost", &fld_ast_cost);
    assert_eq!(
        ctx.eval_probe(&tbl_sup, &fld_sup_probe, &sup_alpha, &rel_avg_expr, false)
            .await,
        json!({ "amount": "40.00", "currency": "USD" })
    );
    let (_, sup_recs) = ctx.list_records(&tbl_sup, false).await;
    assert_eq!(
        find_record(&sup_recs, &sup_empty)["values"][&fld_sup_probe],
        Value::Null
    );
    assert_error_cell(
        &find_record(&sup_recs, &sup_mixed)["values"][&fld_sup_probe],
        "currency.mixed_without_fx",
        "REL_AVG mixed currency",
    );
    tested_catalog_names.insert("REL_AVG".to_owned());

    let rel_min_expr = cat_example("REL_MIN").replace("fld_cost", &fld_ast_cost);
    assert_eq!(
        ctx.eval_probe(&tbl_sup, &fld_sup_probe, &sup_alpha, &rel_min_expr, false)
            .await,
        json!({ "amount": "30.00", "currency": "USD" })
    );
    let (_, sup_recs) = ctx.list_records(&tbl_sup, false).await;
    assert_eq!(
        find_record(&sup_recs, &sup_empty)["values"][&fld_sup_probe],
        Value::Null
    );
    assert_error_cell(
        &find_record(&sup_recs, &sup_mixed)["values"][&fld_sup_probe],
        "currency.mixed_without_fx",
        "REL_MIN mixed currency",
    );
    tested_catalog_names.insert("REL_MIN".to_owned());

    let rel_max_expr = cat_example("REL_MAX").replace("fld_cost", &fld_ast_cost);
    assert_eq!(
        ctx.eval_probe(&tbl_sup, &fld_sup_probe, &sup_alpha, &rel_max_expr, false)
            .await,
        json!({ "amount": "50.00", "currency": "USD" })
    );
    let (_, sup_recs) = ctx.list_records(&tbl_sup, false).await;
    assert_eq!(
        find_record(&sup_recs, &sup_empty)["values"][&fld_sup_probe],
        Value::Null
    );
    assert_error_cell(
        &find_record(&sup_recs, &sup_mixed)["values"][&fld_sup_probe],
        "currency.mixed_without_fx",
        "REL_MAX mixed currency",
    );
    tested_catalog_names.insert("REL_MAX".to_owned());

    // LOOKUP (catalog example on Assets table targeting Suppliers.供应商名)
    let lookup_expr = cat_example("LOOKUP").replace("fld_sup_name", &fld_sup_name);
    assert_eq!(
        ctx.eval_probe(&tbl_ast, &fld_ast_probe, &ast_1, &lookup_expr, false)
            .await,
        json!(["Alpha Cloud"])
    );
    tested_catalog_names.insert("LOOKUP".to_owned());

    // Relation sensitive source protection: owner sees USD 1000.00, viewer gets Redacted / Omitted
    let rel_sec_expr = format!("IFERROR(REL_SUM({{资产}}, \"{fld_ast_secret}\"), 0)");
    assert_eq!(
        ctx.eval_probe(&tbl_sup, &fld_sup_probe, &sup_alpha, &rel_sec_expr, false)
            .await,
        json!({ "amount": "1000.00", "currency": "USD" })
    );
    let (raw_v, v_recs) = ctx.list_records(&tbl_sup, true).await;
    assert!(!raw_v.contains("1000.00") && !raw_v.contains("555.00"));
    assert_eq!(
        find_record(&v_recs, &sup_alpha)["values"][&fld_sup_probe],
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );
    for ch in ["export", "agent"] {
        let (st, _, raw_ch, ch_body) = send_json_raw(
            &ctx.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{tbl_sup}/records/channel-view?channel={ch}",
                ctx.prj_uid
            ),
            Some(&ctx.viewer_ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(!raw_ch.contains("1000.00"));
        assert!(
            find_record(&ch_body["records"], &sup_alpha)["values"]
                .get(&fld_sup_probe)
                .is_none(),
            "sensitive relation formula must be omitted on channel={ch}"
        );
    }

    // Formula referencing a derived Rollup field (both normal & sensitive rollup taint!)
    let _fld_sup_rollup = ctx
        .add_field(
            &tbl_sup,
            json!({
                "name": "CostRollup",
                "field_type": "rollup",
                "config": {
                    "relation_field_uid": fld_sup_assets,
                    "target_field_uid": fld_ast_cost,
                    "op": "sum"
                }
            }),
        )
        .await;
    assert_eq!(
        ctx.eval_probe(
            &tbl_sup,
            &fld_sup_probe,
            &sup_alpha,
            "ROUND({CostRollup} * 1.10, 2)",
            false
        )
        .await,
        json!({ "amount": "88.00", "currency": "USD" })
    );
    let (_, sup_recs_rollup) = ctx.list_records(&tbl_sup, false).await;
    assert_error_cell(
        &find_record(&sup_recs_rollup, &sup_mixed)["values"][&fld_sup_probe],
        "currency.mixed_without_fx",
        "formula over mixed-currency rollup must propagate __error",
    );

    let _fld_sup_sec_rollup = ctx
        .add_field(
            &tbl_sup,
            json!({
                "name": "SecretRollup",
                "field_type": "rollup",
                "config": {
                    "relation_field_uid": fld_sup_assets,
                    "target_field_uid": fld_ast_secret,
                    "op": "sum"
                }
            }),
        )
        .await;
    assert_eq!(
        ctx.eval_probe(
            &tbl_sup,
            &fld_sup_probe,
            &sup_alpha,
            "IFERROR({SecretRollup} * 2, 0)",
            false
        )
        .await,
        json!({ "amount": "2000.00", "currency": "USD" })
    );
    let (raw_rv, rv_recs) = ctx.list_records(&tbl_sup, true).await;
    assert!(!raw_rv.contains("2000.00") && !raw_rv.contains("1000.00"));
    assert_eq!(
        find_record(&rv_recs, &sup_alpha)["values"][&fld_sup_probe],
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );
    for ch in ["export", "agent"] {
        let (st, _, raw_ch, ch_body) = send_json_raw(
            &ctx.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{tbl_sup}/records/channel-view?channel={ch}",
                ctx.prj_uid
            ),
            Some(&ctx.viewer_ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(!raw_ch.contains("2000.00") && !raw_ch.contains("1000.00"));
        assert!(
            find_record(&ch_body["records"], &sup_alpha)["values"]
                .get(&fld_sup_probe)
                .is_none(),
            "formula over sensitive rollup must be omitted on channel={ch}"
        );
    }

    // Assert 100% of function_catalog() entries were exercised!
    assert_eq!(
        tested_catalog_names, expected_catalog_names,
        "every single function_catalog() entry must be tested"
    );
}

#[tokio::test]
async fn t078_chained_formulas_mutation_materialization_and_views() {
    let ctx = bootstrap_ctx("t078b").await;

    // 1. Create Orders table with Price, Qty, SecretMargin, and chained formulas created
    //    in REVERSE order (`GrandTotal` created BEFORE `SubTotal`) to verify topological sort!
    let (tbl_ord, fld_title) = ctx.create_table("Orders", "OrderTitle").await;
    let fld_price = ctx
        .add_field(
            &tbl_ord,
            json!({
                "name": "Price",
                "field_type": "currency",
                "config": { "default_currency": "USD", "scale": 2 }
            }),
        )
        .await;
    let fld_qty = ctx
        .add_field(&tbl_ord, json!({ "name": "Qty", "field_type": "integer" }))
        .await;
    let fld_secret = ctx
        .add_field(
            &tbl_ord,
            json!({
                "name": "SecretMargin",
                "field_type": "decimal",
                "config": {
                    "scale": 2,
                    "sensitive_policy": sensitive_owner_only_policy()
                }
            }),
        )
        .await;
    let fld_grand = ctx
        .add_field(
            &tbl_ord,
            json!({ "name": "GrandTotal", "field_type": "formula" }),
        )
        .await;
    let fld_sub = ctx
        .add_field(
            &tbl_ord,
            json!({ "name": "SubTotal", "field_type": "formula" }),
        )
        .await;
    let fld_secret_chain = ctx
        .add_field(
            &tbl_ord,
            json!({ "name": "SecretChain", "field_type": "formula" }),
        )
        .await;

    ctx.put_formula(&tbl_ord, &fld_sub, "{Price} * {Qty}").await;
    ctx.put_formula(&tbl_ord, &fld_grand, "ROUND({SubTotal} * 1.13, 2)")
        .await;
    ctx.put_formula(
        &tbl_ord,
        &fld_secret_chain,
        "IFERROR({SecretMargin} + 1, 0)",
    )
    .await;

    // 2. POST /records (create_record) immediately materializes chained formulas!
    //    $10.01 * 3 = $30.03; $30.03 * 1.13 = $33.9339 -> ROUND(..., 2) = $33.93
    let created = ctx
        .create_record(
            &tbl_ord,
            json!({
                fld_title.clone(): "ORD-001",
                fld_price.clone(): { "amount": "10.01", "currency": "USD" },
                fld_qty.clone(): 3,
                fld_secret.clone(): "42.50"
            }),
        )
        .await;
    let rec1_uid = created["record_uid"].as_str().unwrap().to_owned();
    assert_eq!(
        created["values"][&fld_sub],
        json!({ "amount": "30.03", "currency": "USD" })
    );
    assert_eq!(
        created["values"][&fld_grand],
        json!({ "amount": "33.93", "currency": "USD" })
    );
    assert_eq!(created["values"][&fld_secret_chain], json!("43.5"));

    // 3. POST /formulas/validate previews chained formula accurately too!
    let val_chain = ctx
        .validate_formula(
            &tbl_ord,
            Some(&fld_grand),
            "ROUND({SubTotal} * 1.13, 2)",
            false,
        )
        .await;
    assert_eq!(val_chain["valid"], true);
    assert_eq!(
        val_chain["preview"],
        json!({ "amount": "33.93", "currency": "USD" })
    );

    // 4. GET /records with column projection selecting ONLY GrandTotal still evaluates SubTotal first!
    let (st, _, proj_body) = send_json(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records?fields={fld_grand}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "projected GET /records failed: {proj_body}"
    );
    let proj_rec = find_record(&proj_body["records"], &rec1_uid);
    assert_eq!(
        proj_rec["values"][&fld_grand],
        json!({ "amount": "33.93", "currency": "USD" })
    );
    assert!(proj_rec["values"].get(&fld_sub).is_none());

    // 5. PATCH /records/{uid} (update_record) recalculates live formulas immediately
    //    $12.50 * 4 = $50.00; $50.00 * 1.13 = $56.50
    let (st, _, upd_body) = send_json(
        &ctx.app,
        "PATCH",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/{rec1_uid}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "values": {
                fld_price.clone(): { "amount": "12.50", "currency": "USD" },
                fld_qty.clone(): 4
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "PATCH record failed: {upd_body}");
    assert_eq!(
        upd_body["record"]["values"][&fld_sub],
        json!({ "amount": "50.00", "currency": "USD" })
    );
    assert_eq!(
        upd_body["record"]["values"][&fld_grand],
        json!({ "amount": "56.50", "currency": "USD" })
    );

    // 6. GET /records/{uid} (get_record_detail) & POST /records/query (query_records)
    //    Owner sees exact values; Viewer sees GrandTotal AND gets Redacted on SecretChain with zero leak!
    let (st, _, detail_owner) = send_json(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/{rec1_uid}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        detail_owner["record"]["values"][&fld_grand],
        json!({ "amount": "56.50", "currency": "USD" })
    );
    assert_eq!(
        detail_owner["record"]["values"][&fld_secret_chain],
        json!("43.5")
    );

    let (st, _, raw_detail_v, detail_v) = send_json_raw(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/{rec1_uid}",
            ctx.prj_uid
        ),
        Some(&ctx.viewer_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!raw_detail_v.contains("42.50") && !raw_detail_v.contains("43.5"));
    assert_eq!(
        detail_v["record"]["values"][&fld_grand],
        json!({ "amount": "56.50", "currency": "USD" })
    );
    assert_eq!(
        detail_v["record"]["values"][&fld_secret_chain],
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );

    let (st, _, raw_query_v, query_v) = send_json_raw(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/query",
            ctx.prj_uid
        ),
        Some(&ctx.viewer_ck),
        Some(&ctx.viewer_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "query_records failed: {raw_query_v}");
    assert!(!raw_query_v.contains("42.50") && !raw_query_v.contains("43.5"));
    let q_rec = find_record(&query_v["records"], &rec1_uid);
    assert_eq!(
        q_rec["values"][&fld_grand],
        json!({ "amount": "56.50", "currency": "USD" })
    );
    assert_eq!(
        q_rec["values"][&fld_secret_chain],
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );

    // 7. DELETE + POST /restore (restore_record) materializes formulas on restored record
    let (st, _, _) = send_json(
        &ctx.app,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/{rec1_uid}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, restored) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/{rec1_uid}/restore",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "restore_record failed: {restored}");
    assert_eq!(
        restored["record"]["values"][&fld_grand],
        json!({ "amount": "56.50", "currency": "USD" })
    );

    // 8. POST /records/batch (batch_mutate_records) materializes formulas on both created & updated
    let (st, _, tbl_meta) = send_json(
        &ctx.app,
        "GET",
        &format!("/api/v1/projects/{}/tables/{tbl_ord}", ctx.prj_uid),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let schema_ver = tbl_meta["table"]["schema_version"].as_i64().unwrap();

    let (st, _, batch_body) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_ord}/records/batch",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "create",
                    "values": {
                        fld_title.clone(): "ORD-002",
                        fld_price.clone(): { "amount": "20.00", "currency": "USD" },
                        fld_qty.clone(): 5
                    }
                },
                {
                    "op": "update",
                    "record_uid": rec1_uid,
                    "values": {
                        fld_qty.clone(): 2
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "batch_records failed: {batch_body}");
    // Created ORD-002: $20 * 5 = $100.00 -> * 1.13 = $113.00
    assert_eq!(
        batch_body["batch"]["created"][0]["values"][&fld_grand],
        json!({ "amount": "113.00", "currency": "USD" })
    );
    // Updated ORD-001: $12.50 * 2 = $25.00 -> * 1.13 = $28.25
    assert_eq!(
        batch_body["batch"]["updated"][0]["values"][&fld_grand],
        json!({ "amount": "28.25", "currency": "USD" })
    );
}
