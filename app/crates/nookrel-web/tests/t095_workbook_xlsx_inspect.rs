//! T095 integration tests: Bounded XLSX decompression, XML depth/XXE guards, `calamine`
//! verification, independent OOXML relationship mapping, worksheet preview, formula extraction,
//! and compatibility report with immutable original SHA-256 preservation.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;
use zip::write::SimpleFileOptions;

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
    let tmp = TempDirGuard::new("t095");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t095"),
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
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val, cookies)
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cur = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cur);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }
    cur.into_inner()
}

fn sample_xlsx_with_compat_features(extra: &[(&str, &[u8])]) -> Vec<u8> {
    let base: &[(&str, &[u8])] = &[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Overview" sheetId="1" r:id="rId1"/>
    <sheet name="SecretSheet" sheetId="2" state="hidden" r:id="rId2"/>
  </sheets>
  <definedNames>
    <definedName name="TaxRate">Overview!$A$2</definedName>
  </definedNames>
</workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rIdExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="https://external.example/feed.xlsx" TargetMode="External"/>
</Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cols><col min="3" max="3" hidden="1"/></cols>
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Item</t></is></c>
      <c r="B1"><f>SUM(A2:A3)</f><v>150</v></c>
    </row>
    <row r="2" hidden="1">
      <c r="A2"><v>100</v></c>
    </row>
    <row r="3">
      <c r="A3"><v>50</v></c>
    </row>
  </sheetData>
  <mergeCells count="1"><mergeCell ref="A1:A2"/></mergeCells>
  <oleObjects><oleObject/></oleObjects>
</worksheet>"#,
        ),
        (
            "xl/worksheets/sheet2.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#,
        ),
        ("xl/media/logo.png", b"\x89PNG\r\n\x1a\n"),
    ];
    let all: Vec<(&str, &[u8])> = base.iter().chain(extra.iter()).copied().collect();
    build_zip(&all)
}

#[tokio::test]
async fn t095_xlsx_inspect_compat_report_and_security_guards_http() {
    let (app, _tmp) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t095",
            "team_name": "Nookrel T095 Team",
            "admin_username": "admin95",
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
        Some(json!({ "identifier": "admin95", "password": "AdminPassword123!" })),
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
        Some(json!({ "name": "T095 XLSX Inspect" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pv["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. Inspect valid XLSX with hidden sheet/row/col, merge, formula, image, external link & unsupported <oleObjects>
    let xlsx_bytes = sample_xlsx_with_compat_features(&[]);
    let xlsx_b64 = base64::engine::general_purpose::STANDARD.encode(&xlsx_bytes);
    let (st, rv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/xlsx/inspect"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "xlsx_base64": xlsx_b64 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "inspect failed: {rv}");
    let rep = &rv["report"];
    assert_eq!(rep["preserved_original_immutable"], true);
    assert_eq!(rep["calamine_verified"], true);
    assert_eq!(rep["calamine_sheet_count"], 2);
    assert_eq!(rep["recommended_mode"], "read_only_preview");
    assert_eq!(rep["sheets"].as_array().unwrap().len(), 2);
    assert_eq!(rep["sheets"][0]["formula_count"], 1);
    assert_eq!(
        rep["sheets"][0]["sample_formulas"][0]["formula"],
        "=SUM(A2:A3)"
    );
    assert_eq!(rep["sheets"][0]["merged_ranges"][0], "A1:A2");
    assert_eq!(rep["sheets"][0]["hidden_rows"][0], 1);
    assert_eq!(rep["sheets"][0]["hidden_cols"][0], 2);
    assert_eq!(rep["sheets"][1]["hidden"], true);
    assert_eq!(rep["images"].as_array().unwrap().len(), 1);
    assert!(!rep["external_connections"].as_array().unwrap().is_empty());
    assert!(!rep["unsupported_elements"].as_array().unwrap().is_empty());

    // 2. Zip bomb (2 MiB zeros -> > 100x compression ratio) rejected BEFORE expansion
    let bomb_zeros = vec![0u8; 2 * 1024 * 1024];
    let bomb_bytes = sample_xlsx_with_compat_features(&[("xl/bomb.xml", &bomb_zeros)]);
    let bomb_b64 = base64::engine::general_purpose::STANDARD.encode(&bomb_bytes);
    let (st_bomb, bv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/xlsx/inspect"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "xlsx_base64": bomb_b64 })),
    )
    .await;
    assert_eq!(
        st_bomb,
        StatusCode::BAD_REQUEST,
        "zip bomb must be rejected: {bv}"
    );

    // 3. DOCTYPE / XXE declaration rejected
    let xxe_bytes = build_zip(&[(
        "xl/workbook.xml",
        br#"<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><workbook/>"#,
    )]);
    let xxe_b64 = base64::engine::general_purpose::STANDARD.encode(&xxe_bytes);
    let (st_xxe, xv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/xlsx/inspect"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "xlsx_base64": xxe_b64 })),
    )
    .await;
    assert_eq!(
        st_xxe,
        StatusCode::BAD_REQUEST,
        "XXE must be rejected: {xv}"
    );
}
