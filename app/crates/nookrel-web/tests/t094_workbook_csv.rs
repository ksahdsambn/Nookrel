//! T094 integration tests: Chunked CSV preview, import & export roundtrip across
//! UTF-8, UTF-8-BOM, and GB18030 with CJK text, delimiters, quotes, embedded newlines,
//! leading zeros (`00123`), and formula-injection-safe CSV export.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::workbook_csv::{CsvEncoding, encode_string_to_csv_bytes};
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
    let tmp = TempDirGuard::new("t094");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t094"),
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
async fn t094_csv_three_encodings_newlines_leading_zeros_and_formula_safety_http() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t094",
            "team_name": "T094 Team",
            "admin_username": "admin94",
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
        Some(json!({ "identifier": "admin94", "password": "StrongPassword!1234" })),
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
        Some(json!({ "name": "CSV Project" })),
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
        Some(json!({ "name": "CSV WB" })),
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

    let sample_csv =
        "编号,城市,备注,公式样文本\n00123,\"北京,海淀\",\"第一行\n第二行\",=CMD|' /C calc'!A0\n";
    for (enc, enc_name) in [
        (CsvEncoding::Utf8, "utf-8"),
        (CsvEncoding::Utf8Bom, "utf-8-bom"),
        (CsvEncoding::Gb18030, "gb18030"),
    ] {
        let raw = encode_string_to_csv_bytes(sample_csv, enc);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw);

        // Preview detects encoding & counts leading zeros / formula-like text
        let (st, pv, _) = json_req(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/csv/preview"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "csv_base64": b64 })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "preview {enc_name}: {pv}");
        assert_eq!(pv["detected_encoding"], enc_name);
        assert_eq!(pv["leading_zero_cells_preserved"], 1);
        assert_eq!(pv["formula_text_cells_neutralized"], 1);
        assert_eq!(pv["preview_rows"][1][0], "00123");
        assert_eq!(pv["preview_rows"][1][1], "北京,海淀");
        assert_eq!(pv["preview_rows"][1][2], "第一行\n第二行");

        // Import into sheet
        let (st, imp, _) = json_req(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/csv/import"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "sheet_uid": s1_uid, "csv_base64": b64, "lease_token": lease })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "import {enc_name}: {imp}");

        // Export back in the same encoding and verify formula-injection neutralization + roundtrip!
        let (st, hdrs, exp_bytes) = raw_req(
            &app,
            "GET",
            &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/export/csv?sheet_uid={s1_uid}&encoding={enc_name}"),
            Some(&cookie),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdrs.get("x-nookrel-csv-encoding").unwrap(), enc_name);
        let (det2, _, rows2) =
            nookrel_adapters::workbook_csv::parse_csv_bytes(&exp_bytes, None, None, 11).unwrap();
        assert_eq!(det2, enc);
        assert_eq!(rows2[1][0], "00123");
        assert_eq!(rows2[1][1], "北京,海淀");
        assert_eq!(rows2[1][2], "第一行\n第二行");
        assert_eq!(rows2[1][3], "'=CMD|' /C calc'!A0");
    }
}
