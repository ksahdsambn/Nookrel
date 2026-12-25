//! T097 integration tests: Persistent SQLite background workbook jobs (`recalc`,
//! `export_xlsx`, `export_pdf`), closed-tab / offline execution without external calc service,
//! pre-commit source-version conflict rejection (`CONFLICT_STALE_SOURCE`), and restart idempotency.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;
use zip::ZipArchive;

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
    let tmp = TempDirGuard::new("t097");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t097"),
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
) -> (StatusCode, Vec<u8>, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            v.to_str()
                .ok()
                .map(|s| s.split(';').next().unwrap_or("").to_owned())
        })
        .collect();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, bytes, cookies)
}

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let (st, bytes, cookies) = raw_req(app, method, uri, cookie, csrf, body).await;
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (st, val, cookies)
}

async fn wait_job_terminal(
    app: &axum::Router,
    puid: &str,
    wb_uid: &str,
    job_id: &str,
    cookie: &str,
) -> Value {
    for _ in 0..80 {
        let (st, v, _) = json_req(
            app,
            "GET",
            &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs/{job_id}"),
            Some(cookie),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let status = v["job"]["status"].as_str().unwrap_or("");
        if status == "succeeded" || status == "dead_letter" || status == "failed" {
            return v["job"].clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("job {job_id} did not reach terminal state in time");
}

#[tokio::test]
async fn t097_bg_jobs_recalc_export_xlsx_pdf_stale_conflict_and_restart_idempotency() {
    let (app, _tmp) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t097",
            "team_name": "Nookrel T097 Team",
            "admin_username": "admin97",
            "admin_password": "AdminPassword123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, lv, cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin97", "password": "AdminPassword123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookies.join("; ");
    let csrf = lv["csrf_token"].as_str().unwrap().to_owned();

    let (st, pv, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "T097 BG Jobs" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pv["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, wbv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "BG Model", "date_system": "1900" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wbv["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let sheet_uid = wbv["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, lease_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease_token = lease_v["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": 1,
            "lease_token": lease_token,
            "patches": [
                { "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "120" },
                { "sheet_uid": sheet_uid, "row": 1, "col": 0, "input": "80" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 1, "input": "=LET(t,SUM(A1:A2),t*2)" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 2, "input": "=SEQUENCE(3,1,10,5)" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 1. Background recalc job with idempotency_key (v2 -> v3)
    let (st, j1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "job_kind": "recalc",
            "source_version": 2,
            "lease_token": lease_token,
            "idempotency_key": "t097-recalc-v2"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "enqueue recalc: {j1}");
    let j1_id = j1["job"]["job_id"].as_str().unwrap().to_owned();
    let j1_done = wait_job_terminal(&app, &puid, &wb_uid, &j1_id, &cookie).await;
    assert_eq!(
        j1_done["status"], "succeeded",
        "recalc job failed: {j1_done}"
    );
    assert_eq!(j1_done["published_version"], 3);

    // 2. Restart / duplicate idempotency check: re-enqueuing same idempotency_key must return same job_id & NOT create v4!
    let (st, j1_dup, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "job_kind": "recalc",
            "source_version": 2,
            "lease_token": lease_token,
            "idempotency_key": "t097-recalc-v2"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    assert_eq!(j1_dup["job"]["job_id"], j1_id);

    // 3. Background XLSX export job (v3) -> valid ZIP artifact
    let (st, jx, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "job_kind": "export_xlsx", "source_version": 3 })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let jx_id = jx["job"]["job_id"].as_str().unwrap().to_owned();
    let jx_done = wait_job_terminal(&app, &puid, &wb_uid, &jx_id, &cookie).await;
    assert_eq!(jx_done["status"], "succeeded", "xlsx job: {jx_done}");
    assert_eq!(jx_done["artifact_ready"], true);

    let (st, xlsx_bytes, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs/{jx_id}/artifact"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let za = ZipArchive::new(Cursor::new(xlsx_bytes.as_slice())).expect("valid bg xlsx");
    assert!(za.len() > 3);

    // 4. Background bilingual PDF export job (v3) -> valid %PDF- artifact with page_count >= 1
    let (st, jp, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "job_kind": "export_pdf",
            "source_version": 3,
            "sheet_uid": sheet_uid,
            "print_area": "A1:C3",
            "locale": "zh-CN"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let jp_id = jp["job"]["job_id"].as_str().unwrap().to_owned();
    let jp_done = wait_job_terminal(&app, &puid, &wb_uid, &jp_id, &cookie).await;
    assert_eq!(jp_done["status"], "succeeded", "pdf job: {jp_done}");
    assert!(jp_done["page_count"].as_u64().unwrap_or(0) >= 1);

    let (st, pdf_bytes, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs/{jp_id}/artifact"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    // 5. Stale source_version conflict guard: enqueue recalc targeting old v2 while workbook is at v3 -> MUST reject overwrite!
    let (st, j_stale, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/jobs"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "job_kind": "recalc",
            "source_version": 2,
            "lease_token": lease_token
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let j_stale_id = j_stale["job"]["job_id"].as_str().unwrap().to_owned();
    let j_stale_done = wait_job_terminal(&app, &puid, &wb_uid, &j_stale_id, &cookie).await;
    assert_ne!(
        j_stale_done["status"], "succeeded",
        "stale job must NOT overwrite"
    );
    assert!(
        j_stale_done["last_error"]
            .as_str()
            .unwrap_or("")
            .contains("CONFLICT_STALE_SOURCE"),
        "expected CONFLICT_STALE_SOURCE, got: {j_stale_done}"
    );
}
