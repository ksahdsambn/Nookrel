//! T089 integration tests: Direct-entry HTTP roundtrip verification of BOTH
//! `ref_03_text_date_1900` (1900 date system, 11 pre+post cells) and
//! `ref_04_date_1904` (1904 date system, 6 pre+post cells), verifying zero date drift on reload.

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
    let tmp = TempDirGuard::new("t089");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t089"),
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
async fn t089_ref_03_1900_and_ref_04_1904_text_date_http_roundtrip() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t089",
            "team_name": "T089 Team",
            "admin_username": "admin89",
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
        Some(json!({ "identifier": "admin89", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "TextDate Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. 1900 workbook (ref_03_text_date_1900)
    let (st, wb3, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "ref_03_text_date_1900", "date_system": "1900" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb3_uid = wb3["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let s3_uid = wb3["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let v3 = wb3["workbook"]["current_version"].as_i64().unwrap();
    let (st, l3, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb3_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease3 = l3["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, p3, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb3_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": v3,
            "lease_token": lease3,
            "patches": [
                { "sheet_uid": s3_uid, "row": 0, "col": 1, "input": "=DATE(2024,1,31)" },
                { "sheet_uid": s3_uid, "row": 1, "col": 1, "input": "=DATE(2025,12,31)" },
                { "sheet_uid": s3_uid, "row": 2, "col": 1, "input": "=DATE(2026,1,1)" },
                { "sheet_uid": s3_uid, "row": 3, "col": 1, "input": "1234.5" },
                { "sheet_uid": s3_uid, "row": 4, "col": 1, "input": "北京" },
                { "sheet_uid": s3_uid, "row": 6, "col": 1, "input": "Shanghai" },
                { "sheet_uid": s3_uid, "row": 1, "col": 4, "input": "=TEXT(B4,\"$#,##0.00\")" },
                { "sheet_uid": s3_uid, "row": 2, "col": 4, "input": "=TEXT(B2,\"yyyy-mm-dd\")" },
                { "sheet_uid": s3_uid, "row": 3, "col": 4, "input": "=TEXTJOIN(\" / \",TRUE,B5:B7)" },
                { "sheet_uid": s3_uid, "row": 4, "col": 4, "input": "=TEXTJOIN(\"-\",FALSE,B5:B7)" },
                { "sheet_uid": s3_uid, "row": 5, "col": 4, "input": "=DAYS(B2,B1)" },
                { "sheet_uid": s3_uid, "row": 6, "col": 4, "input": "=DATEDIF(B1,B2,\"M\")" },
                { "sheet_uid": s3_uid, "row": 7, "col": 4, "input": "=EOMONTH(B1,1)" },
                { "sheet_uid": s3_uid, "row": 9, "col": 4, "input": "=WORKDAY(DATE(2025,12,30),3,B3:B3)" },
                { "sheet_uid": s3_uid, "row": 10, "col": 4, "input": "=NETWORKDAYS(DATE(2025,12,29),DATE(2026,1,5),B3:B3)" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "p3: {p3}");
    let (st, ch3, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb3_uid}/chunks?sheet_uid={s3_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let c3 = &ch3["chunks"][0]["cells"];
    assert_eq!(c3["1,4"]["display_text"], "$1,234.50");
    assert_eq!(c3["2,4"]["display_text"], "2025-12-31");
    assert_eq!(c3["3,4"]["display_text"], "北京 / Shanghai");
    assert_eq!(c3["4,4"]["display_text"], "北京--Shanghai");
    assert_eq!(c3["5,4"]["display_text"], "700");
    assert_eq!(c3["6,4"]["display_text"], "23");
    assert_eq!(c3["7,4"]["display_text"], "45351");
    assert_eq!(c3["9,4"]["display_text"], "46027");
    assert_eq!(c3["10,4"]["display_text"], "5");

    // 2. 1904 workbook (ref_04_date_1904)
    let (st, wb4, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "ref_04_date_1904", "date_system": "1904" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb4_uid = wb4["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let s4_uid = wb4["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let v4 = wb4["workbook"]["current_version"].as_i64().unwrap();
    let (st, l4, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb4_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease4 = l4["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, p4, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb4_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": v4,
            "lease_token": lease4,
            "patches": [
                { "sheet_uid": s4_uid, "row": 0, "col": 1, "input": "=DATE(2024,1,31)" },
                { "sheet_uid": s4_uid, "row": 1, "col": 1, "input": "=DATE(2025,12,31)" },
                { "sheet_uid": s4_uid, "row": 2, "col": 1, "input": "=DATE(2026,12,15)" },
                { "sheet_uid": s4_uid, "row": 1, "col": 4, "input": "=B1" },
                { "sheet_uid": s4_uid, "row": 2, "col": 4, "input": "=EOMONTH(B1,1)" },
                { "sheet_uid": s4_uid, "row": 4, "col": 4, "input": "=WORKDAY(B2,2)" },
                { "sheet_uid": s4_uid, "row": 6, "col": 4, "input": "=TEXT(B3,\"yyyy-mm-dd\")" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "p4: {p4}");
    let (st, ch4, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb4_uid}/chunks?sheet_uid={s4_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let c4 = &ch4["chunks"][0]["cells"];
    assert_eq!(c4["1,4"]["display_text"], "43860");
    assert_eq!(c4["2,4"]["display_text"], "43889");
    assert_eq!(c4["4,4"]["display_text"], "44562");
    assert_eq!(c4["6,4"]["display_text"], "2026-12-15");
}
