//! T083 integration tests: Workbook sheet add, duplicate (independent chunks),
//! rename (rewrites cross-sheet formula refs), reorder (stable sheet_uid links),
//! hide/unhide + last-visible-sheet guard, tab color, delete-preview reference impact,
//! and delete (rejects last visible sheet; recalculates dangling refs to #REF!).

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
    let tmp = TempDirGuard::new("t083");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t083"),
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
async fn t083_sheet_lifecycle_copy_reorder_hide_color_and_delete_impact() {
    let (app, _tmp) = make_app().await;

    let (st, _, _) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t083",
            "team_name": "T083 Team",
            "admin_username": "adm83",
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
        Some(json!({ "identifier": "adm83", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "P83" })),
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
        Some(json!({ "name": "SheetsWB" })),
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

    // Acquire lease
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

    // 1. Cannot hide or delete the sole visible sheet!
    let (st, _, _) = req_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "hidden": true, "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, _, prev_sole) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}/delete-preview"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prev_sole["preview"]["can_delete"], false);
    assert_eq!(prev_sole["preview"]["blocked_reason"], "last_visible_sheet");

    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // 2. Put value 42 in Sheet1!A1, add Sheet2 with formula =Sheet1!A1*2
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": 1,
            "lease_token": lease,
            "patches": [{ "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "42" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, s2_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Summary", "tab_color": "#2563eb", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s2_uid = s2_res["sheet"]["sheet_uid"].as_str().unwrap().to_owned();
    assert_eq!(s2_res["sheet"]["tab_color"], "#2563eb");

    let cur_ver = s2_res["workbook"]["current_version"].as_i64().unwrap();
    let (st, _, p2) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [{ "sheet_uid": s2_uid, "row": 0, "col": 0, "input": "=Sheet1!A1*2" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        p2["result"]["updated_cells"][0]["cell"]["value"]["value"],
        84.0
    );

    // 3. Duplicate Sheet1 -> edit copy A1 to 999 -> original Sheet1!A1 MUST remain 42!
    let (st, _, dup_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}/duplicate"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Sheet1Backup", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let dup_uid = dup_res["sheet"]["sheet_uid"].as_str().unwrap().to_owned();
    let cur_ver = dup_res["workbook"]["current_version"].as_i64().unwrap();

    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [{ "sheet_uid": dup_uid, "row": 0, "col": 0, "input": "999" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, s1_chunks) = req_json(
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
        s1_chunks["chunks"][0]["cells"]["0,0"]["value"]["value"],
        42.0
    );

    // 4. Rename Sheet1 -> DataMain -> verify Summary!A1 formula rewritten to =DataMain!A1*2
    let (st, _, _) = req_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "DataMain", "tab_color": "#16a34a", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, s2_chunks) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s2_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        s2_chunks["chunks"][0]["cells"]["0,0"]["formula"],
        "=DataMain!A1*2"
    );

    // 5. Reorder sheets -> verify stable sheet_uid positions updated
    let (st, _, reord) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/reorder"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "sheet_uids": [s2_uid, dup_uid, s1_uid], "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reord["workbook"]["sheets"][0]["sheet_uid"], s2_uid);
    assert_eq!(reord["workbook"]["sheets"][2]["sheet_uid"], s1_uid);

    // 6. Hide Sheet1Backup -> succeeds because 2 other visible sheets remain
    let (st, _, _) = req_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{dup_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "hidden": true, "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 7. Delete preview for DataMain lists Summary!A1 reference impact!
    let (st, _, prev) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}/delete-preview"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prev["preview"]["can_delete"], true);
    let refs = prev["preview"]["referencing_cells"].as_array().unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0]["sheet_name"], "Summary");
    assert_eq!(refs[0]["address"], "A1");

    // 8. Delete DataMain -> Summary!A1 recalculates to #REF!
    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, s2_after) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s2_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        s2_after["chunks"][0]["cells"]["0,0"]["value"]["value"],
        "#REF!"
    );
}
