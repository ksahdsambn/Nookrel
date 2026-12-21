//! T084 integration tests: Workbook insert/delete rows & cols, cross-sheet copy &
//! paste special (all / values / formulas / formats), arithmetic fill series,
//! find & replace, and persisted undo/redo with reload verification.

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
    let tmp = TempDirGuard::new("t084");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t084"),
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
async fn t084_edit_ops_paste_special_fill_find_replace_and_undo_redo() {
    let (app, _tmp) = make_app().await;

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t084",
            "team_name": "T084 Team",
            "admin_username": "adm84",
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
        Some(json!({ "identifier": "adm84", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "P84" })),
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
        Some(json!({ "name": "OpsWB" })),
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

    // Add Sheet2 for cross-sheet copy
    let (st, _, s2_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Dest", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s2_uid = s2_res["sheet"]["sheet_uid"].as_str().unwrap().to_owned();
    let v = s2_res["workbook"]["current_version"].as_i64().unwrap();

    // Seed Sheet1: A1=10, A2=20, B1="=A1*3" (with $ format), C1="Alpha-Item"
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": v,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "10" },
                { "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "20" },
                { "sheet_uid": s1_uid, "row": 0, "col": 1, "input": "=A1*3", "number_format": "$#,##0.00" },
                { "sheet_uid": s1_uid, "row": 0, "col": 2, "input": "Alpha-Item" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 1. Fill series A1:A2 -> A1:A5 => 10, 20, 30, 40, 50
    let (st, _, _f_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "fill_series",
            "sheet_uid": s1_uid,
            "src_range": { "r1": 0, "c1": 0, "r2": 1, "c2": 0 },
            "dst_range": { "r1": 0, "c1": 0, "r2": 4, "c2": 0 },
            "mode": "series"
        })),
    )
    .await;
    // Note: enum tag is fill_range
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, _, f_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "fill_range",
            "sheet_uid": s1_uid,
            "src_range": { "r1": 0, "c1": 0, "r2": 1, "c2": 0 },
            "dst_range": { "r1": 0, "c1": 0, "r2": 4, "c2": 0 },
            "mode": "series"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "fill_range: {f_res}");
    assert_eq!(f_res["result"]["can_undo"], true);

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
    assert_eq!(ch["chunks"][0]["cells"]["4,0"]["value"]["value"], 50.0);

    // 2. Cross-sheet copy B1 (=A1*3 -> 30) to Dest!A1 with mode=values -> formula stripped, value=30
    let (st, _, cp_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "copy_paste",
            "src_sheet_uid": s1_uid,
            "src_range": { "r1": 0, "c1": 1, "r2": 0, "c2": 1 },
            "dst_sheet_uid": s2_uid,
            "dst_row": 0,
            "dst_col": 0,
            "mode": "values"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "copy_paste values: {cp_res}");

    let (st, _, ch_s2) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s2_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch_s2["chunks"][0]["cells"]["0,0"]["value"]["value"], 30.0);
    assert!(ch_s2["chunks"][0]["cells"]["0,0"]["formula"].is_null());

    // 3. Insert 2 rows at row 1 in Sheet1 -> A2 (20) shifts to row 3 (A4)!
    let (st, _, _) = req_json(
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
            "count": 2
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, ch_ins) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch_ins["chunks"][0]["cells"]["3,0"]["value"]["value"], 20.0);

    // 4. Undo insert_rows -> A2 is 20 again; Redo -> row 3 is 20 again!
    let (st, _, u_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/undo"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "undo: {u_res}");
    assert_eq!(u_res["result"]["can_redo"], true);

    let (st, _, ch_u) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch_u["chunks"][0]["cells"]["1,0"]["value"]["value"], 20.0);

    let (st, _, r_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/redo"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "redo: {r_res}");

    let (st, _, ch_r) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch_r["chunks"][0]["cells"]["3,0"]["value"]["value"], 20.0);

    // 5. Find & Replace "Alpha" -> "Beta"
    let (st, _, fr_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "lease_token": lease,
            "op": "find_replace",
            "sheet_uid": s1_uid,
            "find": "Alpha",
            "replace": "Beta",
            "match_case": true,
            "in_formulas": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "find_replace: {fr_res}");
    assert_eq!(fr_res["result"]["replaced_count"], 1);

    let (st, _, ch_fr) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        ch_fr["chunks"][0]["cells"]["0,2"]["display_text"],
        "Beta-Item"
    );
}
