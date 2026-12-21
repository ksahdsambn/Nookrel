//! T093 integration tests: Print area clipping, page-break preview matching pure-Rust PDF
//! export (with bilingual request-locale headers/footers & CJK ToUnicode), task-workbook links,
//! document range references (live & snapshot + revocation export blocking), and range comments
//! retaining stale anchors after deleting rows.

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
    let tmp = TempDirGuard::new("t093");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t093"),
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

async fn raw_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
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
    let hdrs = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, hdrs, bytes)
}

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let (st, hdrs, bytes) = raw_req(app, method, uri, cookie, csrf, body).await;
    let cookies: Vec<String> = hdrs
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (st, val, cookies)
}

fn cookie_header(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .filter_map(|c| c.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

#[tokio::test]
async fn t093_print_area_bilingual_pdf_task_links_doc_refs_and_stale_comments() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t093",
            "team_name": "T093 Team",
            "admin_username": "admin93",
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
        Some(json!({ "identifier": "admin93", "password": "StrongPassword!1234" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie_header(&cookies);
    let csrf = lval["csrf_token"].as_str().unwrap().to_owned();

    // Create a second non-member user to verify permission revocation anti-leak on doc-refs
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "username": "outsider93",
            "display_name": "Outsider 93",
            "password": "StrongPassword!1234",
            "role": "member"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, out_cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "outsider93", "password": "StrongPassword!1234" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let out_cookie = cookie_header(&out_cookies);

    let (st, pval, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "PrintRefs Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    // Create a task and a workbook
    let (st, tv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tasks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "title": "Verify Q1 Budget Sheet" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "task: {tv}");
    let task_uid = tv["task_uid"].as_str().unwrap().to_owned();

    let (st, wbv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "预算表 Q1" })),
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

    // Populate A1:B6 (inside print area A1:B6) + D1 (SECRET_OUTSIDE_AREA, must NOT print!)
    let mut patches = vec![
        json!({ "sheet_uid": s1_uid, "row": 0, "col": 0, "input": "项目" }),
        json!({ "sheet_uid": s1_uid, "row": 0, "col": 1, "input": "金额" }),
        json!({ "sheet_uid": s1_uid, "row": 0, "col": 3, "input": "SECRET_OUTSIDE_AREA" }),
    ];
    for r in 1..=6u32 {
        patches
            .push(json!({ "sheet_uid": s1_uid, "row": r, "col": 0, "input": format!("条目-{r}") }));
        patches.push(
            json!({ "sheet_uid": s1_uid, "row": r, "col": 1, "input": format!("{}", r * 100) }),
        );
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
    assert_eq!(st, StatusCode::OK, "patch: {pv}");

    // 1. Print preview (zh-CN & en) clipped to A1:B7 with rows_per_page=5 -> 2 pages!
    let (st, prev_zh, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/print-preview?sheet_uid={s1_uid}&print_area=A1:B7&rows_per_page=5&locale=zh-CN"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "preview zh: {prev_zh}");
    assert_eq!(prev_zh["page_count"], 2);
    assert_eq!(prev_zh["locale"], "zh-CN");
    let prev_str = prev_zh.to_string();
    assert!(prev_str.contains("工作簿打印"));
    assert!(prev_str.contains("条目-1"));
    assert!(
        !prev_str.contains("SECRET_OUTSIDE_AREA"),
        "outside print area must be excluded"
    );

    let (st, pdf_hdrs, pdf_bytes) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/export/pdf?sheet_uid={s1_uid}&print_area=A1:B7&rows_per_page=5&locale=en"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pdf_hdrs.get("x-nookrel-page-count").unwrap(), "2");
    assert_eq!(pdf_hdrs.get("x-nookrel-locale").unwrap(), "en");
    assert!(pdf_bytes.starts_with(b"%PDF-1.4"));

    // 2. Task-workbook link
    let (st, tl_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/task-links"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "task_uid": task_uid, "sheet_uid": s1_uid, "range_a1": "A1:B3", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "task link: {tl_v}");
    assert_eq!(tl_v["task_links"].as_array().unwrap().len(), 1);

    // 3. Document range references (live & snapshot) + outsider permission-revoked export blocking!
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/doc-refs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "doc_uid": "doc_demo_1", "sheet_uid": s1_uid, "range_a1": "A2:B2", "mode": "snapshot", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/doc-refs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "doc_uid": "doc_demo_1", "sheet_uid": s1_uid, "range_a1": "A2:B2", "mode": "live", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Update B2 from 100 -> 999
    let cur_ver = pv["result"]["version"].as_i64().unwrap();
    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": cur_ver,
            "lease_token": lease,
            "patches": [{ "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "999" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Admin sees snapshot=100 (stale=true) and live=999 (stale=false)
    let (st, dr_adm, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/doc-refs"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dr_adm["export_blocked"], false);
    assert_eq!(dr_adm["doc_refs"][0]["resolved_rows"][0][1], "100");
    assert_eq!(dr_adm["doc_refs"][0]["stale"], true);
    assert_eq!(dr_adm["doc_refs"][1]["resolved_rows"][0][1], "999");

    // Outsider (no project access) gets blocked=true, export_blocked=true, ZERO leaked cells!
    let (st, dr_out, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/doc-refs"),
        Some(&out_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dr_out["export_blocked"], true);
    assert_eq!(dr_out["doc_refs"][0]["blocked"], true);
    assert_eq!(dr_out["doc_refs"][0]["resolved_rows"], json!([]));

    // 4. Range comment on A3:B3 -> delete row 3 (0-based row 2) -> comment retained with stale=true!
    let (st, rc_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/range-comments"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "sheet_uid": s1_uid, "range_a1": "A3:B3", "body": "Check row 3 total", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "range comment: {rc_v}");
    assert_eq!(rc_v["range_comments"][0]["stale"], false);

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/ops"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "lease_token": lease, "op": "delete_rows", "sheet_uid": s1_uid, "at_row": 2, "count": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, rc_after, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/range-comments?sheet_uid={s1_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rc_after["range_comments"][0]["body"], "Check row 3 total");
    assert_eq!(rc_after["range_comments"][0]["stale"], true);
}
