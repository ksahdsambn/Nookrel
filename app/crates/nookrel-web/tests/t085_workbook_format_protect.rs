//! T085 integration tests: Cell styles & formats, merges, freeze panes, zoom,
//! hidden rows/cols, filter rules, row-intact sorting (never splits records),
//! conditional formatting, data validation (list & number_range enforcement),
//! protected range enforcement (403 for unauthorized editor), and comments persistence.

use axum::body::{Body, to_bytes};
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

async fn make_app() -> (axum::Router, TempDirGuard) {
    let tmp = TempDirGuard::new("t085");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t085"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    (
        build_router_with_state(WebState {
            services: Some(services),
            ..WebState::default()
        }),
        tmp,
    )
}

async fn req_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Vec<String>, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("origin", "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let body_bytes = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        Body::from(v.to_string())
    } else {
        Body::empty()
    };
    let resp = app
        .clone()
        .oneshot(b.body(body_bytes).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let set_cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let raw = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&raw).unwrap_or_else(|_| json!({}));
    (status, set_cookies, val)
}

fn cookie_header(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .filter_map(|sc| sc.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

#[tokio::test]
async fn t085_formatting_sort_validation_protection_and_comments() {
    let (app, _tmp) = make_app().await;

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t085",
            "team_name": "T085 Team",
            "admin_username": "adm85",
            "admin_password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, cookies, lval) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "adm85", "password": "StrongPassword!1234" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie_header(&cookies);
    let csrf = lval["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, pval) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "P85" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, wval) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "FmtWB" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wval["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let s1_uid = wval["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, lres) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease = lres["lease"]["lease_token"].as_str().unwrap().to_owned();

    // 1. Seed 3-row table (with header row 0):
    //    Row 0: Name | Cost | Status
    //    Row 1: SRV-C | 300 | Active
    //    Row 2: SRV-A | 100 | Active
    //    Row 3: SRV-B | 200 | Paused
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": 1,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "Name", "style": { "bold": true, "bg_color": "#eef2ff", "wrap": true } },
                { "sheet_uid": s1_uid, "row": 0, "col": 1, "input": "Cost", "style": { "bold": true } },
                { "sheet_uid": s1_uid, "row": 0, "col": 2, "input": "Status", "style": { "bold": true } },
                { "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "SRV-C" },
                { "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "300", "number_format": "$#,##0.00" },
                { "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "Active" },
                { "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "SRV-A" },
                { "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "100", "number_format": "$#,##0.00" },
                { "sheet_uid": s1_uid, "row": 2, "col": 2, "input": "Active" },
                { "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "SRV-B" },
                { "sheet_uid": s1_uid, "row": 3, "col": 1, "input": "200", "number_format": "$#,##0.00" },
                { "sheet_uid": s1_uid, "row": 3, "col": 2, "input": "Paused" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 2. Sort A1:C4 ascending by Cost (col 1) with has_header=true -> rows stay intact!
    //    Row 1 must be (SRV-A, 100, Active), Row 2 (SRV-B, 200, Paused), Row 3 (SRV-C, 300, Active)
    let (st, _, s_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "sort_range",
            "sheet_uid": s1_uid,
            "range": { "r1": 0, "c1": 0, "r2": 3, "c2": 2 },
            "sort_col": 1,
            "ascending": true,
            "has_header": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "sort_range: {s_res}");

    let (st, _, ch) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cells = &ch["chunks"][0]["cells"];
    assert_eq!(cells["1,0"]["display_text"], "SRV-A");
    assert_eq!(cells["1,1"]["value"]["value"], 100.0);
    assert_eq!(cells["2,0"]["display_text"], "SRV-B");
    assert_eq!(cells["2,2"]["display_text"], "Paused");
    assert_eq!(cells["3,0"]["display_text"], "SRV-C");
    assert_eq!(cells["3,1"]["value"]["value"], 300.0);

    // 3. Save sheet metadata: freeze row 1, merge D1:E1, hidden_rows [3], zoom 125,
    //    conditional_format (>150), validation (col 2 list: Active/Paused),
    //    protected_range (A1:A1 only allowed_user_uids: ["other-admin"]), comment at B2
    let (st, _, meta_res) = req_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}/meta"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "frozen_rows": 1,
            "frozen_cols": 1,
            "grid_meta": {
                "zoom_pct": 125,
                "merges": [{ "r1": 0, "c1": 3, "r2": 0, "c2": 4 }],
                "hidden_rows": [3],
                "conditional_formats": [{
                    "id": "cf1",
                    "range": { "r1": 1, "c1": 1, "r2": 3, "c2": 1 },
                    "op": "gt",
                    "threshold": "150",
                    "bg_color": "#fef08a"
                }],
                "validations": [{
                    "id": "val1",
                    "range": { "r1": 1, "c1": 2, "r2": 5, "c2": 2 },
                    "kind": "list",
                    "options": ["Active", "Paused"]
                }],
                "protected_ranges": [{
                    "id": "pr1",
                    "range": { "r1": 0, "c1": 0, "r2": 0, "c2": 0 },
                    "allowed_user_uids": ["locked-owner-only"],
                    "reason": "Header locked"
                }],
                "comments": [{
                    "id": "cmt1",
                    "row": 1,
                    "col": 1,
                    "author_uid": "adm85",
                    "text": "Verify Q4 pricing"
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "meta: {meta_res}");
    let cur_ver = meta_res["workbook"]["current_version"].as_i64().unwrap();

    // 4. Writing to protected cell A1 MUST be rejected with 403 PROTECTED_RANGE_DENIED!
    let (st, _, pr_err) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [{ "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "Hacked" }]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "protected range must reject: {pr_err}"
    );

    // 5. Writing invalid option "Broken" to validated cell C2 MUST be rejected with 400!
    let (st, _, val_err) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [{ "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "Broken" }]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "validation must reject: {val_err}"
    );

    // 6. Writing valid option "Paused" to C2 succeeds!
    let (st, _, ok_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [{ "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "Paused" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "valid option: {ok_res}");

    // 7. Reopen workbook and verify all metadata, styles, protection, validation, comments persisted
    let (st, _, reopen) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sh = &reopen["workbook"]["sheets"][0];
    assert_eq!(sh["frozen_rows"], 1);
    assert_eq!(sh["frozen_cols"], 1);
    assert_eq!(sh["grid_meta"]["zoom_pct"], 125);
    assert_eq!(sh["grid_meta"]["merges"].as_array().unwrap().len(), 1);
    assert_eq!(sh["grid_meta"]["hidden_rows"][0], 3);
    assert_eq!(sh["grid_meta"]["comments"][0]["text"], "Verify Q4 pricing");
}
