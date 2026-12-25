//! T099 integration tests:
//! - Multi-sheet & region selection, header row, unique key, and source_row_1based tracking
//! - Hidden rows/cols, merged regions, and date system warnings
//! - Inference & parsing of leading-zero IDs, long numeric IDs, phone, currency, percent,
//!   scientific notation, pure calendar dates, timezone datetimes, and verified Rust formulas
//! - Unverified formulas MUST be flagged and block default conversion until explicit policy is chosen

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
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
    let tmp = TempDirGuard::new("t099");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t099"),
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
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&bytes).to_string() }));
    (status, val, cookies)
}

async fn upload_bytes(
    app: &axum::Router,
    project_uid: &str,
    cookie: &str,
    csrf: &str,
    name: &str,
    mime: &str,
    data: &[u8],
) -> Value {
    let (s, init, _) = json_req(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "file_name": name,
            "declared_mime": mime,
            "total_size_bytes": data.len(),
            "chunk_size_bytes": data.len().max(1),
            "conflict_strategy": "new_version"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "init upload: {init}");
    let session_uid = init["session_uid"].as_str().unwrap().to_owned();

    let req = Request::builder()
        .method("PUT")
        .uri(format!(
            "/api/v1/projects/{project_uid}/uploads/{session_uid}/chunks/0"
        ))
        .header(header::ORIGIN, "http://localhost:8080")
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(data.to_vec()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let (s, done, _) = json_req(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/uploads/{session_uid}/complete"),
        Some(cookie),
        Some(csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "complete upload: {done}");
    done
}

fn build_multi_sheet_xlsx() -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    let mut zw = zip::ZipWriter::new(&mut buf);
    let opts = SimpleFileOptions::default();

    zw.start_file("[Content_Types].xml", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    )
    .unwrap();

    zw.start_file("_rels/.rels", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    )
    .unwrap();

    zw.start_file("xl/workbook.xml", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Assets" sheetId="1" r:id="rId1"/>
    <sheet name="BadFormulas" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#,
    )
    .unwrap();

    zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#,
    )
    .unwrap();

    zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cols><col min="9" max="9" hidden="1"/></cols>
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>AssetID</t></is></c>
      <c r="B1" t="inlineStr"><is><t>Phone</t></is></c>
      <c r="C1" t="inlineStr"><is><t>MonthlyUSD</t></is></c>
      <c r="D1" t="inlineStr"><is><t>Discount</t></is></c>
      <c r="E1" t="inlineStr"><is><t>SciMetric</t></is></c>
      <c r="F1" t="inlineStr"><is><t>RenewDate</t></is></c>
      <c r="G1" t="inlineStr"><is><t>CreatedAt</t></is></c>
      <c r="H1" t="inlineStr"><is><t>AnnualCalc</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>00101</t></is></c>
      <c r="B2" t="inlineStr"><is><t>+86-13800138000</t></is></c>
      <c r="C2" t="inlineStr"><is><t>$30.00</t></is></c>
      <c r="D2" t="inlineStr"><is><t>12.5%</t></is></c>
      <c r="E2" t="inlineStr"><is><t>1.23E+05</t></is></c>
      <c r="F2" t="inlineStr"><is><t>2026-12-20</t></is></c>
      <c r="G2" t="inlineStr"><is><t>2026-12-15T08:30:00+08:00</t></is></c>
      <c r="H2"><f>30*12</f><v>360</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>110101199001011234</t></is></c>
      <c r="B3" t="inlineStr"><is><t>010-88886666</t></is></c>
      <c r="C3" t="inlineStr"><is><t>$45.50</t></is></c>
      <c r="D3" t="inlineStr"><is><t>5%</t></is></c>
      <c r="E3" t="inlineStr"><is><t>4.5e-2</t></is></c>
      <c r="F3" t="inlineStr"><is><t>2026-12-25</t></is></c>
      <c r="G3" t="inlineStr"><is><t>2026-12-15T23:45:00-05:00</t></is></c>
      <c r="H3"><f>45.5*12</f><v>546</v></c>
    </row>
    <row r="4" hidden="1">
      <c r="A4" t="inlineStr"><is><t>00999</t></is></c>
      <c r="B4" t="inlineStr"><is><t>010-99990000</t></is></c>
      <c r="C4" t="inlineStr"><is><t>$10.00</t></is></c>
      <c r="D4" t="inlineStr"><is><t>0%</t></is></c>
      <c r="E4" t="inlineStr"><is><t>1.0E+02</t></is></c>
      <c r="F4" t="inlineStr"><is><t>2026-12-30</t></is></c>
      <c r="G4" t="inlineStr"><is><t>2026-12-16T00:00:00Z</t></is></c>
      <c r="H4"><f>10*12</f><v>120</v></c>
    </row>
  </sheetData>
  <mergeCells count="1"><mergeCell ref="J1:K1"/></mergeCells>
</worksheet>"#,
    )
    .unwrap();

    zw.start_file("xl/worksheets/sheet2.xml", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Item</t></is></c>
      <c r="B1" t="inlineStr"><is><t>BrokenFormula</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Node-1</t></is></c>
      <c r="B2"><f>UNSUPPORTED_CUSTOM_FN(A2)</f><v>9999</v></c>
    </row>
  </sheetData>
</worksheet>"#,
    )
    .unwrap();

    zw.finish().unwrap();
    buf.into_inner()
}

#[tokio::test]
async fn t099_multi_sheet_infer_types_source_rows_and_unverified_formula_block() {
    let (app, _tmp) = make_app().await;

    let (s, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t099",
            "team_name": "Nookrel T099 Team",
            "admin_username": "admin99",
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
        Some(json!({ "identifier": "admin99", "password": "AdminPassword#2026!" })),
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
        Some(json!({ "name": "T099 Import Project" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let project_uid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // Upload multi-sheet XLSX
    let xlsx = build_multi_sheet_xlsx();
    let up = upload_bytes(
        &app,
        &project_uid,
        &cookie,
        &csrf,
        "multi_assets.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        &xlsx,
    )
    .await;
    let file_uid = up["file_uid"].as_str().unwrap().to_owned();

    // Create import session
    let (s, sess, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "source_kind": "file",
            "source_file_uid": file_uid,
            "source_format": "xlsx",
            "target_mode": "new_table",
            "target_table_name": "Assets"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let session_uid = sess["session_uid"].as_str().unwrap().to_owned();

    // 1. Inspect both sheets
    let (s, insp, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/inspect"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "regions": [
                { "sheet_name": "Assets", "range": "A1:H4", "header_row_1based": 1, "target_table_name": "AssetsTbl" },
                { "sheet_name": "BadFormulas", "header_row_1based": 1, "target_table_name": "BadTbl" }
            ]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "inspect: {insp}");
    assert_eq!(insp["date_system"].as_str(), Some("1900"));
    assert_eq!(insp["sheets"].as_array().unwrap().len(), 2);

    // Hidden rows/cols and merged regions reported
    let assets_sheet = &insp["sheets"][0];
    assert_eq!(assets_sheet["hidden_rows_1based"], json!([4]));
    assert_eq!(assets_sheet["hidden_cols_0based"], json!([8]));
    assert_eq!(assets_sheet["merged_regions"], json!(["J1:K1"]));

    // Check inferred column types on Assets region
    let cols = insp["regions"][0]["columns"].as_array().unwrap();
    let col_type = |name: &str| {
        cols.iter()
            .find(|c| c["header_name"].as_str() == Some(name))
            .unwrap()["inferred_type"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        col_type("AssetID"),
        "text",
        "leading zero + 18-digit ID must be text"
    );
    assert_eq!(col_type("Phone"), "phone");
    assert_eq!(col_type("MonthlyUSD"), "currency");
    assert_eq!(col_type("Discount"), "percent");
    assert_eq!(col_type("SciMetric"), "decimal");
    assert_eq!(col_type("RenewDate"), "date");
    assert_eq!(col_type("CreatedAt"), "datetime");
    assert_eq!(col_type("AnnualCalc"), "integer");

    // Check parsed typed values & source_row_1based
    let row0 = &insp["regions"][0]["sample_rows"][0];
    assert_eq!(row0["source_row_1based"], json!(2));
    assert_eq!(row0["typed_cells"]["AssetID"], json!("00101"));
    assert_eq!(row0["typed_cells"]["Phone"], json!("+86-13800138000"));
    assert_eq!(
        row0["typed_cells"]["MonthlyUSD"],
        json!({ "amount": "30.00", "currency": "USD" })
    );
    assert_eq!(row0["typed_cells"]["Discount"], json!(12.5));
    assert_eq!(row0["typed_cells"]["SciMetric"], json!(123000.0));
    assert_eq!(row0["typed_cells"]["RenewDate"], json!("2026-12-20"));
    assert_eq!(
        row0["typed_cells"]["CreatedAt"],
        json!("2026-12-15T08:30:00+08:00")
    );
    assert_eq!(row0["typed_cells"]["AnnualCalc"], json!(360));

    let row1 = &insp["regions"][0]["sample_rows"][1];
    assert_eq!(row1["source_row_1based"], json!(3));
    assert_eq!(row1["typed_cells"]["AssetID"], json!("110101199001011234"));
    assert_eq!(row1["typed_cells"]["SciMetric"], json!(0.045));
    assert_eq!(
        row1["typed_cells"]["CreatedAt"],
        json!("2026-12-15T23:45:00-05:00")
    );
    assert_eq!(row1["typed_cells"]["AnnualCalc"], json!(546));

    // Unverified formula MUST be flagged and block default conversion!
    assert_eq!(insp["default_conversion_blocked"], json!(true));
    let unv = insp["unverified_formulas"].as_array().unwrap();
    assert_eq!(unv.len(), 1);
    assert_eq!(unv[0]["sheet_name"], json!("BadFormulas"));
    assert_eq!(unv[0]["cell_ref"], json!("B2"));
    assert_eq!(unv[0]["source_row_1based"], json!(2));

    // 2. Attempt saving mapping WITHOUT explicit unverified_formula_policy -> 409 CONFLICT
    let mapping_payload = |policy: Option<&str>| {
        json!({
            "unverified_formula_policy": policy,
            "regions": [
                {
                    "sheet_name": "Assets",
                    "range": "A1:H4",
                    "header_row_1based": 1,
                    "target_table_name": "AssetsTbl",
                    "unique_key_columns": ["AssetID"],
                    "columns": [
                        { "source_col_index": 0, "source_header": "AssetID", "target_field_name": "AssetID", "target_field_type": "text" },
                        { "source_col_index": 2, "source_header": "MonthlyUSD", "target_field_name": "MonthlyUSD", "target_field_type": "currency", "currency_code": "USD" }
                    ]
                },
                {
                    "sheet_name": "BadFormulas",
                    "header_row_1based": 1,
                    "target_table_name": "BadTbl",
                    "unique_key_columns": ["Item"],
                    "columns": [
                        { "source_col_index": 0, "source_header": "Item", "target_field_name": "Item", "target_field_type": "text" },
                        { "source_col_index": 1, "source_header": "BrokenFormula", "target_field_name": "BrokenFormula", "target_field_type": "text" }
                    ]
                }
            ]
        })
    };

    let (s_blk, blk_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/mapping"),
        Some(&cookie),
        Some(&csrf),
        Some(mapping_payload(None)),
    )
    .await;
    assert_eq!(
        s_blk,
        StatusCode::CONFLICT,
        "unverified formula must block default mapping save: {blk_v}"
    );
    assert!(
        blk_v["message"]
            .as_str()
            .unwrap_or("")
            .contains("UNVERIFIED_FORMULA_BLOCKED")
    );

    // 3. Explicit unverified_formula_policy ("skip_row") succeeds and persists mapping
    let (s_ok, ok_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/mapping"),
        Some(&cookie),
        Some(&csrf),
        Some(mapping_payload(Some("skip_row"))),
    )
    .await;
    assert_eq!(s_ok, StatusCode::OK, "explicit policy mapping save: {ok_v}");
    assert_eq!(ok_v["session"]["status"], json!("configured"));
    assert_eq!(
        ok_v["session"]["config"]["regions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
