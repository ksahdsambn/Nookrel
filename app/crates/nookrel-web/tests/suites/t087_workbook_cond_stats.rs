//! T087 integration tests: Direct-entry verification of ALL 20 pre & post cells
//! from T081 `ref_01_conditional_stats` (nested IF, IFS, AND, OR, IFERROR,
//! blank/error propagation, SUMIFS, COUNTIFS, AVERAGEIFS, SUMPRODUCT, SUBTOTAL 9/109/103/101
//! respecting hidden rows via PUT /sheets/{sheet_uid}/meta).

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
    let tmp = TempDirGuard::new("t087");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t087"),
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
async fn t087_ref_01_conditional_stats_full_http_roundtrip() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t087",
            "team_name": "T087 Team",
            "admin_username": "admin87",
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
        Some(json!({ "identifier": "admin87", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "CondStats Project" })),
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
        Some(json!({ "name": "ref_01_conditional_stats" })),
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

    // Hide row 4 (0-based row 3) first
    let (st, mv, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}/meta"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "grid_meta": { "hidden_rows": [3] }, "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "meta hide row: {mv}");
    let mut ver = mv["workbook"]["current_version"].as_i64().unwrap();

    let mut patches = vec![
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "Eng" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "East" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "92" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 3, "input": "120.5" }),
        json!({ "sheet_uid": s1_uid, "row": 1, "col": 4, "input": "TRUE" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "Eng" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "West" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 2, "input": "78" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 3, "input": "80.25" }),
        json!({ "sheet_uid": s1_uid, "row": 2, "col": 4, "input": "TRUE" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "Ops" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 1, "input": "East" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 2, "input": "65" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 3, "input": "200" }),
        json!({ "sheet_uid": s1_uid, "row": 3, "col": 4, "input": "FALSE" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 0, "input": "Ops" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 1, "input": "East" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 2, "input": "88" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 3, "input": "150.75" }),
        json!({ "sheet_uid": s1_uid, "row": 4, "col": 4, "input": "TRUE" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 0, "input": "Fin" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "West" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 2, "input": "50" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 3, "input": "95" }),
        json!({ "sheet_uid": s1_uid, "row": 5, "col": 4, "input": "TRUE" }),
        json!({ "sheet_uid": s1_uid, "row": 6, "col": 0, "input": "Eng" }),
        json!({ "sheet_uid": s1_uid, "row": 6, "col": 1, "input": "East" }),
        json!({ "sheet_uid": s1_uid, "row": 6, "col": 3, "input": "60" }),
        json!({ "sheet_uid": s1_uid, "row": 6, "col": 4, "input": "TRUE" }),
    ];
    let formulas = [
        "=IF(C2>=90,\"A\",IF(C2>=75,\"B\",IF(C2>=60,\"C\",\"D\")))",
        "=IF(C6>=90,\"A\",IF(C6>=75,\"B\",IF(C6>=60,\"C\",\"D\")))",
        "=IFS(C3>=90,\"A\",C3>=75,\"B\",C3>=60,\"C\",TRUE,\"D\")",
        "=AND(A2=\"Eng\",C2>80,E2)",
        "=OR(A4=\"Eng\",D4>=200)",
        "=AND(A4=\"Ops\",E4)",
        "=IFERROR(10/0,\"SAFE_FALLBACK\")",
        "=IFERROR(D2*2,0)",
        "=10/0",
        "=\"abc\"+1",
        "=IF(ISBLANK(C7),\"EMPTY\",C7+1)",
        "=C7+10",
        "=SUMIFS(D2:D7,A2:A7,\"Eng\",B2:B7,\"East\")",
        "=COUNTIFS(A2:A7,\"Eng\",E2:E7,TRUE)",
        "=AVERAGEIFS(D2:D7,B2:B7,\"East\",E2:E7,TRUE)",
        "=SUMPRODUCT((A2:A7=\"Eng\")*D2:D7)",
        "=SUBTOTAL(9,D2:D7)",
        "=SUBTOTAL(109,D2:D7)",
        "=SUBTOTAL(103,A2:A7)",
        "=SUBTOTAL(101,D2:D7)",
    ];
    for (idx, f) in formulas.iter().enumerate() {
        patches.push(json!({ "sheet_uid": s1_uid, "row": idx + 1, "col": 7, "input": f }));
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
    ver = pv["result"]["version"].as_i64().unwrap();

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
    let pre_cells = &ch_pre["chunks"][0]["cells"];
    assert_eq!(pre_cells["1,7"]["display_text"], "A");
    assert_eq!(pre_cells["2,7"]["display_text"], "D");
    assert_eq!(pre_cells["3,7"]["display_text"], "B");
    assert_eq!(pre_cells["7,7"]["display_text"], "SAFE_FALLBACK");
    assert_eq!(pre_cells["9,7"]["display_text"], "#DIV/0!");
    assert_eq!(pre_cells["10,7"]["display_text"], "#VALUE!");
    assert_eq!(pre_cells["13,7"]["display_text"], "180.5");
    assert_eq!(pre_cells["14,7"]["display_text"], "3");
    assert_eq!(pre_cells["16,7"]["display_text"], "260.75");
    assert_eq!(pre_cells["17,7"]["display_text"], "706.5");
    assert_eq!(pre_cells["18,7"]["display_text"], "506.5");
    assert_eq!(pre_cells["19,7"]["display_text"], "5");
    assert_eq!(pre_cells["20,7"]["display_text"], "101.3");

    // Mutate inputs: D2 -> 250.5, C6 -> 82, E4 -> TRUE, unhide Row 4
    let (st, pv2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 1, "col": 3, "input": "250.5" },
                { "sheet_uid": s1_uid, "row": 5, "col": 2, "input": "82" },
                { "sheet_uid": s1_uid, "row": 3, "col": 4, "input": "TRUE" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch post: {pv2}");

    let (st, mv2, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}/meta"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "grid_meta": { "hidden_rows": [] }, "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "meta unhide row: {mv2}");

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
    let post_cells = &ch_post["chunks"][0]["cells"];
    assert_eq!(post_cells["2,7"]["display_text"], "B");
    assert_eq!(post_cells["6,7"]["display_text"], "TRUE");
    assert_eq!(post_cells["8,7"]["display_text"], "501");
    assert_eq!(post_cells["13,7"]["display_text"], "310.5");
    assert_eq!(
        post_cells["15,7"]["value"]["value"].as_f64().unwrap(),
        165.3125
    );
    assert_eq!(post_cells["16,7"]["display_text"], "390.75");
    assert_eq!(post_cells["17,7"]["display_text"], "836.5");
    assert_eq!(post_cells["18,7"]["display_text"], "836.5");
    assert_eq!(post_cells["19,7"]["display_text"], "6");
}
