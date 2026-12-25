//! T086 integration tests: Named ranges (create/rename/delete error propagation),
//! structured table references (`Orders[Amount]`, `Orders[@Amount]`),
//! relative/absolute/mixed ref relocation on copy/paste & insert/delete rows/cols,
//! cross-sheet dependency tracing (`GET /trace`), and cycle detection.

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
    let tmp = TempDirGuard::new("t086");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t086"),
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

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(tok) = csrf {
        b = b.header("x-csrf-token", tok);
    }
    let req = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        b.body(Body::from(v.to_string())).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val, cookies)
}

fn cookie_header(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .filter_map(|c| c.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

async fn setup_admin_and_project(app: &axum::Router) -> (String, String, String) {
    let (st, val, _) = json_req(
        app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t086",
            "team_name": "T086 Team",
            "admin_username": "admin86",
            "admin_password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "init: {val}");

    let (st, lval, cookies) = json_req(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin86", "password": "StrongPassword!1234" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login: {lval}");
    let cookie = cookie_header(&cookies);
    let csrf = lval["csrf_token"].as_str().unwrap().to_owned();

    let (st, pval, _) = json_req(
        app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Refs Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "project: {pval}");
    let puid = pval["project"]["project_uid"].as_str().unwrap().to_owned();
    (cookie, csrf, puid)
}

async fn get_cell(
    app: &axum::Router,
    cookie: &str,
    puid: &str,
    wb_uid: &str,
    sheet_uid: &str,
    row: u32,
    col: u32,
) -> Option<Value> {
    let (st, val, _) = json_req(
        app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={sheet_uid}"),
        Some(cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let key = format!("{row},{col}");
    for ch in val["chunks"].as_array().unwrap() {
        if let Some(c) = ch["cells"].get(&key) {
            return Some(c.clone());
        }
    }
    None
}

#[tokio::test]
async fn t086_named_ranges_structured_refs_relocation_tracing_and_cycles() {
    let (app, _guard) = make_app().await;
    let (cookie, csrf, puid) = setup_admin_and_project(&app).await;

    // 1. Create workbook + second sheet "Summary" + acquire lease
    let (st, wbv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "T086 Refs" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wbv["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let s1_uid = wbv["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, lv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease = lv["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, add_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Summary", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "add sheet: {add_v}");
    let s2_uid = add_v["workbook"]["sheets"][1]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let ver = add_v["workbook"]["current_version"].as_i64().unwrap();

    // 2. Define named range TaxRate = Sheet1!$D$1 and structured table Orders on Sheet1 A1:C3
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "Item" },
                { "sheet_uid": s1_uid, "row": 0, "col": 1, "input": "Amount" },
                { "sheet_uid": s1_uid, "row": 0, "col": 2, "input": "Total" },
                { "sheet_uid": s1_uid, "row": 0, "col": 3, "input": "0.1" },
                { "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "CPU" },
                { "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "100" },
                { "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "=Orders[@Amount]*(1+TaxRate)" },
                { "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "RAM" },
                { "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "200" },
                { "sheet_uid": s1_uid, "row": 2, "col": 2, "input": "=Orders[@Amount]*(1+TaxRate)" },
                { "sheet_uid": s2_uid, "row": 0, "col": 0, "input": "=SUM(Orders[Total])" },
                { "sheet_uid": s2_uid, "row": 1, "col": 0, "input": "=Sheet1!B2+$A$1" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, nr_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/named-ranges"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "TaxRate",
            "ref_expr": "=Sheet1!$D$1",
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "upsert named range: {nr_v}");

    let (st, tbl_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "tables": [{
                "name": "Orders",
                "sheet": "Sheet1",
                "r1": 0, "c1": 0, "r2": 2, "c2": 2,
                "columns": ["Item", "Amount", "Total"],
                "has_header": true
            }],
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "set tables: {tbl_v}");

    // Verify structured ref + named range evaluation
    let c2 = get_cell(&app, &cookie, &puid, &wb_uid, &s1_uid, 1, 2)
        .await
        .unwrap();
    assert_eq!(c2["display_text"], "110");
    let sum_a1 = get_cell(&app, &cookie, &puid, &wb_uid, &s2_uid, 0, 0)
        .await
        .unwrap();
    assert_eq!(sum_a1["display_text"], "330");

    // 3. Trace precedents & dependents across sheets
    let (st, tr_v, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/trace?sheet_uid={s1_uid}&row=1&col=2"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "trace: {tr_v}");
    let precs: Vec<String> = serde_json::from_value(tr_v["precedents"].clone()).unwrap();
    let deps: Vec<String> = serde_json::from_value(tr_v["dependents"].clone()).unwrap();
    assert!(precs.contains(&"Sheet1!B2".to_owned()), "precs={precs:?}");
    assert!(precs.contains(&"Sheet1!D1".to_owned()), "precs={precs:?}");
    assert!(deps.contains(&"Summary!A1".to_owned()), "deps={deps:?}");

    // 4. Rename named range TaxRate -> VatRate and verify formula rewrite + value preserved
    let (st, ren_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/named-ranges"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "VatRate",
            "rename_from": "TaxRate",
            "ref_expr": "=Sheet1!$D$1",
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "rename named range: {ren_v}");
    let c2_after = get_cell(&app, &cookie, &puid, &wb_uid, &s1_uid, 1, 2)
        .await
        .unwrap();
    assert_eq!(c2_after["formula"], "=Orders[@Amount]*(1+VatRate)");
    assert_eq!(c2_after["display_text"], "110");

    // 5. CopyPaste with mixed/relative/absolute refs: Summary!A2 (=Sheet1!B2+$A$1) -> Summary!B3
    let (st, cp_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "copy_paste",
            "src_sheet_uid": s2_uid,
            "src_range": { "r1": 1, "c1": 0, "r2": 1, "c2": 0 },
            "dst_sheet_uid": s2_uid,
            "dst_row": 2,
            "dst_col": 1,
            "mode": "formulas"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "copy_paste: {cp_v}");
    let b3 = get_cell(&app, &cookie, &puid, &wb_uid, &s2_uid, 2, 1)
        .await
        .unwrap();
    assert_eq!(b3["formula"], "=Sheet1!C3+$A$1");

    // 6. Insert row on Sheet1 at row 1 -> Summary!A2 (=Sheet1!B2+$A$1) shifts to =Sheet1!B3+$A$1
    let (st, ins_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "insert_rows",
            "sheet_uid": s1_uid,
            "at_row": 1,
            "count": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "insert_rows: {ins_v}");
    let a2_shifted = get_cell(&app, &cookie, &puid, &wb_uid, &s2_uid, 1, 0)
        .await
        .unwrap();
    assert_eq!(a2_shifted["formula"], "=Sheet1!B3+$A$1");

    // 7. Delete named range VatRate -> formulas referencing it propagate #NAME?
    let (st, del_v, _) = json_req(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/named-ranges"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "VatRate",
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete named range: {del_v}");
    let c3_err = get_cell(&app, &cookie, &puid, &wb_uid, &s1_uid, 2, 2)
        .await
        .unwrap();
    assert_eq!(c3_err["display_text"], "#NAME?");

    // 8. Circular reference terminates cleanly and reports cycles
    let cur_ver = del_v["workbook"]["current_version"].as_i64().unwrap();
    let (st, cyc_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s2_uid, "row": 5, "col": 0, "input": "=B6+1" },
                { "sheet_uid": s2_uid, "row": 5, "col": 1, "input": "=A6+1" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "cycle patch: {cyc_v}");
    assert!(!cyc_v["result"]["cycles"].as_array().unwrap().is_empty());
}
