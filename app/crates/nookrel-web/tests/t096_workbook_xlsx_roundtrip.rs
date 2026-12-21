//! T096 integration tests: XLSX editable-copy import, dependency mutation, recalc,
//! `rust_xlsxwriter` baseline export, and custom OOXML preservation & patch roundtrip
//! (retaining editable `_xlfn.`/`_xlpm.`/array formulas, hidden rows, and unedited chart/pivot parts).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;
use zip::ZipArchive;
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
    let tmp = TempDirGuard::new("t096");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t096"),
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

fn build_rich_xlsx() -> Vec<u8> {
    let mut cur = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cur);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let entries: &[(&str, &[u8])] = &[
            (
                "[Content_Types].xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><workbookPr defaultThemeVersion="202300"/><sheets><sheet name="Model" sheetId="1" r:id="rId1"/></sheets><definedNames><definedName name="BaseRate">Model!$A$1</definedName></definedNames></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rIdCC" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/></Relationships>"#,
            ),
            (
                "xl/calcChain.xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
            ),
            (
                "xl/charts/chart1.xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart/></c:chartSpace>"#,
            ),
            (
                "xl/pivotCache/pivotCacheDefinition1.xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>10</v></c><c r="B1" s="1"><f>_xlfn.LET(_xlpm.x,BaseRate*2,_xlpm.x+5)</f><v>25</v></c></row><row r="2"><c r="A2" cm="1"><f t="array" ref="A2:A4">_xlfn.SEQUENCE(3,1,1,1)</f><v>1</v></c></row><row r="3"><c r="A3"><v>2</v></c></row><row r="4"><c r="A4"><v>3</v></c></row></sheetData></worksheet>"#,
            ),
        ];
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }
    cur.into_inner()
}

#[tokio::test]
async fn t096_xlsx_import_mutate_recalc_export_preserves_formulas_and_unedited_ooxml_parts() {
    let (app, _tmp) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t096",
            "team_name": "Nookrel T096 Team",
            "admin_username": "admin96",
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
        Some(json!({ "identifier": "admin96", "password": "AdminPassword123!" })),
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
        Some(json!({ "name": "T096 XLSX Roundtrip" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pv["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. Import XLSX editable copy
    let orig_bytes = build_rich_xlsx();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&orig_bytes);
    let (st, iv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/import/xlsx"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Imported Model", "xlsx_base64": b64 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "import failed: {iv}");
    let wb_uid = iv["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let sheet_uid = iv["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(iv["imported_formulas"], 2);

    // 2. Acquire lease & mutate A1 from 10 -> 50 -> B1 = LET(x, BaseRate*2, x+5) must recalc to 105!
    let (st, lease_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "lease: {lease_v}");
    let lease_token = lease_v["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, patch_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": 1,
            "lease_token": lease_token,
            "patches": [{ "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "50" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch: {patch_v}");

    // 3. Export XLSX and inspect exported ZIP parts
    let (st, exp_bytes, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/export/xlsx"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mut za = ZipArchive::new(Cursor::new(exp_bytes.as_slice())).expect("valid exported zip");
    assert!(
        za.by_name("xl/calcChain.xml").is_err(),
        "stale calcChain must be stripped"
    );
    assert!(
        za.by_name("xl/charts/chart1.xml").is_ok(),
        "unedited chart must be preserved"
    );

    let mut pc_xml = String::new();
    za.by_name("xl/pivotCache/pivotCacheDefinition1.xml")
        .unwrap()
        .read_to_string(&mut pc_xml)
        .unwrap();
    assert!(pc_xml.contains("refreshOnLoad=\"1\""));

    let mut s1_xml = String::new();
    za.by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut s1_xml)
        .unwrap();
    assert!(
        s1_xml.contains("_xlfn.LET(_xlpm.x,BaseRate*2,_xlpm.x+5)</f><v>105</v>"),
        "exported formula must remain editable with updated value 105: {s1_xml}"
    );
    assert!(
        s1_xml.contains("t=\"array\" ref=\"A2:A4\">_xlfn.SEQUENCE(3,1,1,1)</f>"),
        "dynamic array formula must be preserved: {s1_xml}"
    );
}
