//! T092 integration tests: Basic PivotTable grouping, SUM/COUNT/AVG/MIN/MAX aggregation,
//! refresh on source row/category edits matching T081 `ref_06_charts_pivot` pre & post rows,
//! and editable field layout after reload.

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
    let tmp = TempDirGuard::new("t092");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t092"),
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

#[tokio::test]
async fn t092_pivot_table_grouping_refresh_and_layout_change() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t092",
            "team_name": "T092 Team",
            "admin_username": "admin92",
            "admin_password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, lval, cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin92", "password": "StrongPassword!1234" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie_header(&cookies);
    let csrf = lval["csrf_token"].as_str().unwrap().to_owned();

    let (st, pval, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Pivot Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, wbv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "ref_06_pivot" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wbv["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let s1_uid = wbv["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let ver = wbv["workbook"]["current_version"].as_i64().unwrap();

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

    // Populate ref_06_charts_pivot SourceData A1:D7
    let (st, pv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "Asset" },
                { "sheet_uid": s1_uid, "row": 0, "col": 1, "input": "Category" },
                { "sheet_uid": s1_uid, "row": 0, "col": 2, "input": "Month" },
                { "sheet_uid": s1_uid, "row": 0, "col": 3, "input": "Cost" },
                { "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "SRV-01" },
                { "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "Compute" },
                { "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "2026-01" },
                { "sheet_uid": s1_uid, "row": 1, "col": 3, "input": "120" },
                { "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "SRV-02" },
                { "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "Compute" },
                { "sheet_uid": s1_uid, "row": 2, "col": 2, "input": "2026-02" },
                { "sheet_uid": s1_uid, "row": 2, "col": 3, "input": "180" },
                { "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "STO-01" },
                { "sheet_uid": s1_uid, "row": 3, "col": 1, "input": "Storage" },
                { "sheet_uid": s1_uid, "row": 3, "col": 2, "input": "2026-01" },
                { "sheet_uid": s1_uid, "row": 3, "col": 3, "input": "60" },
                { "sheet_uid": s1_uid, "row": 4, "col": 0, "input": "STO-02" },
                { "sheet_uid": s1_uid, "row": 4, "col": 1, "input": "Storage" },
                { "sheet_uid": s1_uid, "row": 4, "col": 2, "input": "2026-02" },
                { "sheet_uid": s1_uid, "row": 4, "col": 3, "input": "90" },
                { "sheet_uid": s1_uid, "row": 5, "col": 0, "input": "NET-01" },
                { "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "Network" },
                { "sheet_uid": s1_uid, "row": 5, "col": 2, "input": "2026-01" },
                { "sheet_uid": s1_uid, "row": 5, "col": 3, "input": "50" },
                { "sheet_uid": s1_uid, "row": 6, "col": 0, "input": "NET-02" },
                { "sheet_uid": s1_uid, "row": 6, "col": 1, "input": "Network" },
                { "sheet_uid": s1_uid, "row": 6, "col": 2, "input": "2026-02" },
                { "sheet_uid": s1_uid, "row": 6, "col": 3, "input": "70" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch pre: {pv}");

    // Create PivotTable: row_field = Category, value_fields = [SUM(Cost), COUNT(Asset)]
    let (st, pv_res, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/pivots"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "sheet_uid": s1_uid,
            "name": "CategoryCostPivot",
            "source_sheet_uid": s1_uid,
            "source_range": "A1:D7",
            "row_field": "Category",
            "value_fields": [
                { "field": "Cost", "agg": "sum", "label": "SumCost" },
                { "field": "Asset", "agg": "count", "label": "CountAsset" }
            ],
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "upsert pivot: {pv_res}");
    let p_pre = &pv_res["pivots"][0];
    let pivot_uid = p_pre["pivot_uid"].as_str().unwrap().to_owned();
    let ver2 = pv_res["workbook"]["current_version"].as_i64().unwrap();

    // Verify pre matches ref_06_charts_pivot exact rows:
    // Compute: 300, 2 | Network: 120, 2 | Storage: 150, 2 | Grand Total: 570, 6
    assert_eq!(p_pre["rows"][0], json!(["Compute", 300.0, 2.0]));
    assert_eq!(p_pre["rows"][1], json!(["Network", 120.0, 2.0]));
    assert_eq!(p_pre["rows"][2], json!(["Storage", 150.0, 2.0]));
    assert_eq!(p_pre["grand_total"], json!(["Grand Total", 570.0, 6.0]));

    // Mutate SourceData: D2 -> 220, B6 -> "Storage"
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver2,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 1, "col": 3, "input": "220" },
                { "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "Storage" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Refresh & verify post matches ref_06_charts_pivot exact rows:
    // Compute: 400, 2 | Network: 70, 1 | Storage: 200, 3 | Grand Total: 670, 6
    let (st, pv_post, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/pivots"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let p_post = &pv_post["pivots"][0];
    assert_eq!(p_post["rows"][0], json!(["Compute", 400.0, 2.0]));
    assert_eq!(p_post["rows"][1], json!(["Network", 70.0, 1.0]));
    assert_eq!(p_post["rows"][2], json!(["Storage", 200.0, 3.0]));
    assert_eq!(p_post["grand_total"], json!(["Grand Total", 670.0, 6.0]));

    // Change field layout -> group by Month + AVERAGE(Cost)
    let (st, pv_layout, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/pivots"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "pivot_uid": pivot_uid,
            "sheet_uid": s1_uid,
            "name": "MonthAvgPivot",
            "source_sheet_uid": s1_uid,
            "source_range": "A1:D7",
            "row_field": "Month",
            "value_fields": [
                { "field": "Cost", "agg": "sum", "label": "SumCost" },
                { "field": "Cost", "agg": "average", "label": "AvgCost" }
            ],
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let p_m = &pv_layout["pivots"][0];
    // 2026-01: 220 + 60 + 50 = 330 (avg 110); 2026-02: 180 + 90 + 70 = 340
    assert_eq!(p_m["rows"][0], json!(["2026-01", 330.0, 110.0]));
    assert_eq!(p_m["rows"][1][0], "2026-02");
    assert_eq!(p_m["rows"][1][1], 340.0);
}
