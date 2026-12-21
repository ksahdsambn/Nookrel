//! T101 integration tests:
//! - Mixed bad rows -> default zero publish (409 IMPORT_VALIDATION_FAILED)
//! - Explicit allow_partial_valid -> publishes valid rows only, records failed rows & source_row_mappings
//! - Bilingual report locked to request locale (survives UI locale change) + error CSV download
//! - Idempotent failed-row retry (zero duplicates)
//! - Batch rollback reverts untouched rows and protects subsequent manual edits in conflicts
//! - Existing workbook range -> structured table conversion with source_row_mappings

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
    let tmp = TempDirGuard::new("t101");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t101"),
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
) -> (StatusCode, Vec<u8>, Vec<String>, Option<String>) {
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
    let lang = resp
        .headers()
        .get(header::CONTENT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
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
    (status, bytes, cookies, lang)
}

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let (s, bytes, cookies, _) = raw_req(app, method, uri, cookie, csrf, body).await;
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&bytes).to_string() }));
    (s, val, cookies)
}

async fn upload_csv(
    app: &axum::Router,
    project_uid: &str,
    cookie: &str,
    csrf: &str,
    name: &str,
    csv: &str,
) -> String {
    let data = csv.as_bytes();
    let (s, init, _) = json_req(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": name,
            "declared_mime": "text/csv",
            "total_size_bytes": data.len(),
            "chunk_size_bytes": data.len().max(1),
            "conflict_strategy": "new_version"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let suid = init["session_uid"].as_str().unwrap().to_owned();
    let req = Request::builder()
        .method("PUT")
        .uri(format!(
            "/api/v1/projects/{project_uid}/uploads/{suid}/chunks/0"
        ))
        .header(header::ORIGIN, "http://localhost:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(data.to_vec()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(req).await.unwrap().status(),
        StatusCode::OK
    );
    let (s, done, _) = json_req(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads/{suid}/complete"),
        Some(cookie),
        Some(csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    done["file_uid"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn t101_publish_partial_retry_rollback_bilingual_and_workbook_range() {
    let (app, _tmp) = make_app().await;

    let (s, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t101",
            "team_name": "Nookrel T101 Team",
            "admin_username": "admin101",
            "admin_password": "AdminPassword#2026!"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    let (s, la, cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin101", "password": "AdminPassword#2026!" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let cookie = cookies.join("; ");
    let csrf = la["csrf_token"].as_str().unwrap().to_owned();

    let (s, proj, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "T101 Publish Project" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let project_uid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. Upload CSV with 2 valid rows and 1 bad row (non-integer Count)
    let csv = ["Code,Count", "00101,10", "00102,20", "00103,NOT_A_NUM"].join("\n");
    let file_uid = upload_csv(&app, &project_uid, &cookie, &csrf, "mixed.csv", &csv).await;

    let (s, sess, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "source_kind": "file",
            "source_file_uid": file_uid,
            "source_format": "csv",
            "target_mode": "new_table",
            "target_table_name": "MixedAssets"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let session_uid = sess["session_uid"].as_str().unwrap().to_owned();

    let (s, _, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/mapping"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "regions": [{
                "sheet_name": "CSV",
                "header_row_1based": 1,
                "target_table_name": "MixedAssets",
                "unique_key_columns": ["Code"],
                "columns": [
                    { "source_col_index": 0, "source_header": "Code", "target_field_name": "Code", "target_field_type": "text" },
                    { "source_col_index": 1, "source_header": "Count", "target_field_name": "Count", "target_field_type": "integer" }
                ]
            }]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, plan_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/plan"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "import_mode": "create_new" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(plan_v["plan"]["total_summary"]["error_count"], json!(1));

    // 2. Default publish MUST reject with 409 and create ZERO tables/records
    let (s_def, def_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/publish"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "allow_partial_valid": false, "locale": "en" })),
    )
    .await;
    assert_eq!(
        s_def,
        StatusCode::CONFLICT,
        "default publish must block bad rows: {def_v}"
    );
    let (s_t0, t0, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_t0, StatusCode::OK);
    assert_eq!(t0["tables"].as_array().unwrap().len(), 0);

    // 3. Explicit allow_partial_valid=true in English -> publishes 2 valid rows, leaves 1 failed
    let (s_pub, pub_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/publish"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "allow_partial_valid": true, "locale": "en" })),
    )
    .await;
    assert_eq!(s_pub, StatusCode::OK, "partial publish: {pub_v}");
    let rep = &pub_v["report"];
    assert_eq!(rep["request_locale"], json!("en"));
    assert_eq!(rep["report_title"], json!("Data Table Import Report"));
    assert_eq!(rep["read_count"], json!(3));
    assert_eq!(rep["created_count"], json!(2));
    assert_eq!(rep["failed_count"], json!(1));
    assert_eq!(rep["source_row_mappings"].as_array().unwrap().len(), 2);
    let table_uid = rep["created_table_uids"][0].as_str().unwrap().to_owned();
    let rec1_uid = rep["source_row_mappings"][0]["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Download errors.csv -> locked to request locale "en"
    let (s_csv, csv_bytes, _, lang) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/errors.csv"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_csv, StatusCode::OK);
    assert_eq!(lang.as_deref(), Some("en"));
    let csv_text = String::from_utf8(csv_bytes).unwrap();
    assert!(csv_text.starts_with("Sheet,SourceRow,TargetTable,Reason,ValuesJSON"));
    assert!(csv_text.contains("CSV,4,"));

    // 4. Retry fixed row 4 -> succeeds without duplicating rows 2 & 3; second retry is a no-op
    let retry_body = json!({
        "fixes": [{
            "sheet_name": "CSV",
            "source_row_1based": 4,
            "values": { "Code": "00103", "Count": "42" }
        }]
    });
    let (s_ret, ret_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/retry"),
        Some(&cookie),
        Some(&csrf),
        Some(retry_body.clone()),
    )
    .await;
    assert_eq!(s_ret, StatusCode::OK, "retry: {ret_v}");
    assert_eq!(ret_v["report"]["created_count"], json!(3));
    assert_eq!(ret_v["report"]["failed_count"], json!(0));
    assert_eq!(ret_v["session"]["status"], json!("published"));

    // Second retry with same fix must NOT duplicate
    let (s_ret2, ret_v2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/retry"),
        Some(&cookie),
        Some(&csrf),
        Some(retry_body),
    )
    .await;
    assert_eq!(s_ret2, StatusCode::OK);
    assert_eq!(ret_v2["report"]["created_count"], json!(3));

    // 5. Manually edit rec1 (bumping version 1 -> 2), then rollback batch -> protects manual edit!
    let (s_tbl, tbl_detail, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_tbl, StatusCode::OK);
    let count_fuid = tbl_detail["table"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"].as_str() == Some("Count"))
        .unwrap()["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (s_edit, edit_v, _) = json_req(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}/records/{rec1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": 1,
            "values": { count_fuid.clone(): 999 }
        })),
    )
    .await;
    assert_eq!(s_edit, StatusCode::OK, "manual edit: {edit_v}");

    let (s_rb, rb_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/rollback"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_rb, StatusCode::OK, "rollback: {rb_v}");
    assert_eq!(rb_v["reverted_count"], json!(2));
    assert_eq!(rb_v["conflict_count"], json!(1));
    assert_eq!(rb_v["conflicts"][0]["record_uid"], json!(rec1_uid));
    assert_eq!(
        rb_v["conflicts"][0]["reason"],
        json!("modified_after_import")
    );

    // Verify ONLY manually edited record remains with Count == 999
    let (s_recs, recs_v, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_recs, StatusCode::OK);
    let rec_arr = recs_v["records"].as_array().unwrap();
    assert_eq!(rec_arr.len(), 1);
    assert_eq!(rec_arr[0]["record_uid"], json!(rec1_uid));
    assert_eq!(rec_arr[0]["values"][&count_fuid], json!(999));

    // 6. Existing workbook range -> independent structured table conversion (zh-CN report)
    let (s_wb, wb_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "SourceWB" })),
    )
    .await;
    assert_eq!(s_wb, StatusCode::CREATED);
    let wb_uid = wb_v["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sh_uid = wb_v["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sh_name = wb_v["workbook"]["sheets"][0]["name"]
        .as_str()
        .unwrap()
        .to_owned();

    let (s_l, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_l, StatusCode::OK);

    let (s_p, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": wb_v["workbook"]["current_version"],
            "patches": [
                { "sheet_uid": sh_uid, "row": 0, "col": 0, "input": "Server" },
                { "sheet_uid": sh_uid, "row": 0, "col": 1, "input": "Cost" },
                { "sheet_uid": sh_uid, "row": 1, "col": 0, "input": "srv-a" },
                { "sheet_uid": sh_uid, "row": 1, "col": 1, "input": "30" },
                { "sheet_uid": sh_uid, "row": 2, "col": 0, "input": "srv-b" },
                { "sheet_uid": sh_uid, "row": 2, "col": 1, "input": "40" }
            ]
        })),
    )
    .await;
    assert_eq!(s_p, StatusCode::OK);

    let (s_ws, ws_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "source_kind": "workbook_range",
            "source_workbook_uid": wb_uid,
            "source_format": "workbook_range",
            "target_mode": "new_table",
            "target_table_name": "FromWorkbookTbl"
        })),
    )
    .await;
    assert_eq!(s_ws, StatusCode::CREATED, "wb import session: {ws_v}");
    let wb_sess_uid = ws_v["session_uid"].as_str().unwrap().to_owned();

    let (s_wm, wm_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{wb_sess_uid}/mapping"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "regions": [{
                "sheet_name": sh_name,
                "range": "A1:B3",
                "header_row_1based": 1,
                "target_table_name": "FromWorkbookTbl",
                "unique_key_columns": ["Server"],
                "columns": [
                    { "source_col_index": 0, "source_header": "Server", "target_field_name": "Server", "target_field_type": "text" },
                    { "source_col_index": 1, "source_header": "Cost", "target_field_name": "Cost", "target_field_type": "integer" }
                ]
            }]
        })),
    )
    .await;
    assert_eq!(s_wm, StatusCode::OK, "wm: {wm_v}");

    let (s_wp, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{wb_sess_uid}/plan"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "import_mode": "create_new" })),
    )
    .await;
    assert_eq!(s_wp, StatusCode::OK);

    let (s_wpub, wpub_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{wb_sess_uid}/publish"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "allow_partial_valid": false, "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(s_wpub, StatusCode::OK, "wb publish: {wpub_v}");
    assert_eq!(
        wpub_v["report"]["report_title"],
        json!("数据表导入完成报告")
    );
    assert_eq!(
        wpub_v["report"]["created_count"],
        json!(2),
        "wpub: {wpub_v}"
    );
    assert_eq!(
        wpub_v["report"]["source_row_mappings"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
