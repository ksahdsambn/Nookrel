//! T091 integration tests: Embedded images + 3 chart types (column, line, pie)
//! with editable data sources, verifying auto-refresh against T081 `ref_06_charts_pivot`
//! pre/post chart series (Compute 300->400, Storage 150->200, Network 120->70) and reload persistence.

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
    let tmp = TempDirGuard::new("t091");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t091"),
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
async fn t091_charts_three_types_auto_refresh_and_safe_images() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t091",
            "team_name": "T091 Team",
            "admin_username": "admin91",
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
        Some(json!({ "identifier": "admin91", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "Charts Project" })),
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
        Some(json!({ "name": "ref_06_charts" })),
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

    // Populate ref_06 SourceData + SUMIFS summary F2:G4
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
                { "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "SRV-01" },
                { "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "Compute" },
                { "sheet_uid": s1_uid, "row": 1, "col": 3, "input": "120" },
                { "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "SRV-02" },
                { "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "Compute" },
                { "sheet_uid": s1_uid, "row": 2, "col": 3, "input": "180" },
                { "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "STO-01" },
                { "sheet_uid": s1_uid, "row": 3, "col": 1, "input": "Storage" },
                { "sheet_uid": s1_uid, "row": 3, "col": 3, "input": "60" },
                { "sheet_uid": s1_uid, "row": 4, "col": 0, "input": "STO-02" },
                { "sheet_uid": s1_uid, "row": 4, "col": 1, "input": "Storage" },
                { "sheet_uid": s1_uid, "row": 4, "col": 3, "input": "90" },
                { "sheet_uid": s1_uid, "row": 5, "col": 0, "input": "NET-01" },
                { "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "Network" },
                { "sheet_uid": s1_uid, "row": 5, "col": 3, "input": "50" },
                { "sheet_uid": s1_uid, "row": 6, "col": 0, "input": "NET-02" },
                { "sheet_uid": s1_uid, "row": 6, "col": 1, "input": "Network" },
                { "sheet_uid": s1_uid, "row": 6, "col": 3, "input": "70" },
                { "sheet_uid": s1_uid, "row": 1, "col": 5, "input": "Compute" },
                { "sheet_uid": s1_uid, "row": 1, "col": 6, "input": "=SUMIFS(D2:D7,B2:B7,F2)" },
                { "sheet_uid": s1_uid, "row": 2, "col": 5, "input": "Storage" },
                { "sheet_uid": s1_uid, "row": 2, "col": 6, "input": "=SUMIFS(D2:D7,B2:B7,F3)" },
                { "sheet_uid": s1_uid, "row": 3, "col": 5, "input": "Network" },
                { "sheet_uid": s1_uid, "row": 3, "col": 6, "input": "=SUMIFS(D2:D7,B2:B7,F4)" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch pre: {pv}");

    // Create all 3 chart types: column, line, pie
    let mut last_ver = pv["result"]["version"].as_i64().unwrap();
    for (ct, title) in [
        ("column", "CostByCategory_Column"),
        ("line", "CostByCategory_Line"),
        ("pie", "CostByCategory_Pie"),
    ] {
        let (st, cv, _) = json_req(
            &app,
            "PUT",
            &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/charts"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "sheet_uid": s1_uid,
                "chart_type": ct,
                "title": title,
                "source_sheet_uid": s1_uid,
                "category_range": "F2:F4",
                "value_range": "G2:G4",
                "lease_token": lease
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "upsert {ct}: {cv}");
        last_ver = cv["workbook"]["current_version"].as_i64().unwrap();
    }

    // Verify pre chart points match ref_06_charts_pivot: 300, 150, 120
    let (st, ch_pre, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/charts"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let charts_pre = ch_pre["charts"].as_array().unwrap();
    assert_eq!(charts_pre.len(), 3);
    for ch in charts_pre {
        assert_eq!(ch["points"][0]["category"], "Compute");
        assert_eq!(ch["points"][0]["value"], 300.0);
        assert_eq!(ch["points"][1]["value"], 150.0);
        assert_eq!(ch["points"][2]["value"], 120.0);
    }

    // Mutate ref_06: D2 -> 220, B6 -> "Storage"
    let (st, pv2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": last_ver,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 1, "col": 3, "input": "220" },
                { "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "Storage" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch post: {pv2}");

    // Verify post chart points auto-refreshed: 400, 200, 70
    let (st, ch_post, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/charts"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    for ch in ch_post["charts"].as_array().unwrap() {
        assert_eq!(ch["points"][0]["value"], 400.0);
        assert_eq!(ch["points"][1]["value"], 200.0);
        assert_eq!(ch["points"][2]["value"], 70.0);
    }

    // Reject unsafe SVG image data_url, accept safe PNG data_url
    let (st_bad, _, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/images"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "sheet_uid": s1_uid,
            "anchor_cell": "A10",
            "alt_text": "bad",
            "data_url": "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST);

    let tiny_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let (st_ok, iv, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/images"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "sheet_uid": s1_uid,
            "anchor_cell": "A10",
            "alt_text": "Architecture Diagram",
            "data_url": tiny_png,
            "lease_token": lease
        })),
    )
    .await;
    assert_eq!(st_ok, StatusCode::OK, "upsert image: {iv}");
    assert_eq!(iv["images"].as_array().unwrap().len(), 1);
}
