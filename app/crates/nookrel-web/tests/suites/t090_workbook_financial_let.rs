//! T090 integration tests: Direct-entry HTTP roundtrip verification of ALL 12 pre & post cells
//! from T081 `ref_05_numeric_financial_composite` (ROUND precision, PMT, NPV, IRR + #NUM!,
//! LET local bindings, mixed refs, and 200-row cross-sheet LargeRange dependency).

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
    let tmp = TempDirGuard::new("t090");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t090"),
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
async fn t090_ref_05_financial_let_200_rows_http_roundtrip() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t090",
            "team_name": "T090 Team",
            "admin_username": "admin90",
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
        Some(json!({ "identifier": "admin90", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "FinComp Project" })),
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
        Some(json!({ "name": "ref_05_numeric_financial_composite" })),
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
        Some(json!({ "name": "LargeRange", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s2_uid = add_v["workbook"]["sheets"][1]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let ver = add_v["workbook"]["current_version"].as_i64().unwrap();

    let mut patches = vec![
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "-10000" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "3000" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "4200" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 0, "input": "6800" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 0, "input": "2500" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "1000" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "2000" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 1, "input": "3000" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 1, "input": "4000" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "5000" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "0.08" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 2, "input": "12" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 2, "input": "100000" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 7, "input": "=ROUND(0.1+0.2,2)" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 7, "input": "=ROUND(1234.565,2)" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 7, "input": "=ROUND(1234.56,-2)" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 7, "input": "=PMT(C2/12,C3*5,C4)" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 7, "input": "=NPV(C2,A3:A6)+A2" }),
        json!({ "sheet_uid": s1_uid, "row": 6, "col": 7, "input": "=IRR(A2:A6)" }),
        json!({ "sheet_uid": s1_uid, "row": 7, "col": 7, "input": "=IRR(B2:B6)" }),
        json!({ "sheet_uid": s1_uid, "row": 8, "col": 7, "input": "=LET(r,C2/12,n,C3*5,p,PMT(r,n,C4),ROUND(ABS(p)*n-C4,2))" }),
        json!({ "sheet_uid": s1_uid, "row": 11, "col": 7, "input": "=SUM(LargeRange!B2:B201)" }),
        json!({ "sheet_uid": s1_uid, "row": 12, "col": 7, "input": "=LET(s,SUM(LargeRange!B2:B201),IF(s>20000,ROUND(s*0.1,2),0))" }),
    ];
    for r in 1..=200u32 {
        let v = (f64::from(r) * 1.25 * 100.0).round() / 100.0;
        patches.push(json!({ "sheet_uid": s2_uid, "row": r, "col": 1, "input": format!("{v}") }));
    }

    let (st, pv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "expected_version": ver, "lease_token": lease, "patches": patches })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch pre: {pv}");
    let ver2 = pv["result"]["version"].as_i64().unwrap();

    let (st, ch_pre, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let c = &ch_pre["chunks"][0]["cells"];
    assert_eq!(c["1,7"]["display_text"], "0.3");
    assert_eq!(c["2,7"]["display_text"], "1234.57");
    assert_eq!(c["3,7"]["display_text"], "1200");
    assert!((c["4,7"]["value"]["value"].as_f64().unwrap() - (-2027.6394288413683)).abs() < 1e-8);
    assert!((c["5,7"]["value"]["value"].as_f64().unwrap() - 3614.2346939735526).abs() < 1e-8);
    assert!((c["6,7"]["value"]["value"].as_f64().unwrap() - 0.2279812928274545).abs() < 1e-8);
    assert_eq!(c["7,7"]["display_text"], "#NUM!");
    assert_eq!(c["8,7"]["display_text"], "21658.37");
    assert_eq!(c["11,7"]["display_text"], "25125");
    assert_eq!(c["12,7"]["display_text"], "2512.5");

    // Mutate: C2 -> 0.06, A4 -> 5200, LargeRange!B2 -> 1001.25
    let (st, pv2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver2,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "0.06" },
                { "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "5200" },
                { "sheet_uid": s2_uid, "row": 1, "col": 1, "input": "1001.25" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch post: {pv2}");

    let (st, ch_post, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cp = &ch_post["chunks"][0]["cells"];
    assert!((cp["4,7"]["value"]["value"].as_f64().unwrap() - (-1933.2801529427916)).abs() < 1e-8);
    assert!((cp["5,7"]["value"]["value"].as_f64().unwrap() - 5147.8154500340315).abs() < 1e-8);
    assert!((cp["6,7"]["value"]["value"].as_f64().unwrap() - 0.26260516039430315).abs() < 1e-8);
    assert_eq!(cp["8,7"]["display_text"], "15996.81");
    assert_eq!(cp["11,7"]["display_text"], "26125");
    assert_eq!(cp["12,7"]["display_text"], "2612.5");
}
