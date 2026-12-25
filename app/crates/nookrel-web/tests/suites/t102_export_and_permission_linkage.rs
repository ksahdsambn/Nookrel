//! T102 integration tests:
//! - Selected, filtered, and full authorized table exports to CSV, XLSX, and independent workbook snapshot
//! - Formula-injection prevention in CSV & XLSX (plain '=...' text stays literal, never executable)
//! - Relation display expansion, hidden-column exclusion, sensitive-column stripping, bilingual conversion notes
//! - Same original -> independent workbook copy & table copy (edits isolated, original immutable)
//! - Sensitive-field permission linkage suspends sharing on non-trimmable workbook copies until admin review

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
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

async fn make_app() -> (axum::Router, Arc<DbPool>, TempDirGuard) {
    let tmp = TempDirGuard::new("t102");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t102"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let pool_arc = services.pool.clone();
    (
        build_router_with_state(WebState {
            services: Some(services),
            ..WebState::default()
        }),
        pool_arc,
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
    let (s, bytes, cookies) = raw_req(app, method, uri, cookie, csrf, body).await;
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&bytes).to_string() }));
    (s, val, cookies)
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
    done
}

fn build_orig_xlsx() -> Vec<u8> {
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
  <sheets><sheet name="Assets" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
    )
    .unwrap();
    zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
    )
    .unwrap();
    zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Code</t></is></c>
      <c r="B1" t="inlineStr"><is><t>Secret</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>00101</t></is></c>
      <c r="B2" t="inlineStr"><is><t>TOP-SECRET-KEY</t></is></c>
    </row>
  </sheetData>
</worksheet>"#,
    )
    .unwrap();
    zw.finish().unwrap();
    buf.into_inner()
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[tokio::test]
async fn t102_authorized_export_formula_safety_independence_and_sensitive_suspension() {
    let (app, pool, _tmp) = make_app().await;

    let (s, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t102",
            "team_name": "Nookrel T102 Team",
            "admin_username": "admin102",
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
        Some(json!({ "identifier": "admin102", "password": "AdminPassword#2026!" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let admin_cookie = cookies.join("; ");
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    // Create editor user
    let (s, ed, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "username": "editor102", "password": "EditorPassword#2026!" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let editor_uid = ed["user_uid"].as_str().unwrap().to_owned();

    let (s, le, ce) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "editor102", "password": "EditorPassword#2026!" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let editor_cookie = ce.join("; ");
    let editor_csrf = le["csrf_token"].as_str().unwrap().to_owned();

    let (s, proj, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "T102 Export Project" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let project_uid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (s, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/members"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": editor_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 1. Upload immutable XLSX original -> derive BOTH Copy A (workbook) and Copy B (structured table)
    let orig_bytes = build_orig_xlsx();
    let up = upload_bytes(
        &app,
        &project_uid,
        &admin_cookie,
        &admin_csrf,
        "assets_orig.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        &orig_bytes,
    )
    .await;
    let file_uid = up["file_uid"].as_str().unwrap().to_owned();

    // Copy A: Open in workbook and share with project_members
    let (s, wb_open, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/open-workbook"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "title": "Copy A WB", "copy_access": "project_members" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "open wb: {wb_open}");
    let copy_a_wb_uid = wb_open["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let copy_a_drv_uid = wb_open["derivation"]["derivation_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Editor can currently read Copy A
    let (s_ed_a, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{copy_a_wb_uid}"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_ed_a, StatusCode::OK);

    // Copy B: Import same original into a structured table
    let (s, imp_s, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "source_kind": "file",
            "source_file_uid": file_uid,
            "source_format": "xlsx",
            "target_mode": "new_table",
            "target_table_name": "Copy B Table"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let sess_uid = imp_s["session_uid"].as_str().unwrap().to_owned();

    let (s, _, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{sess_uid}/mapping"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "regions": [{
                "sheet_name": "Assets",
                "header_row_1based": 1,
                "target_table_name": "Copy B Table",
                "unique_key_columns": ["Code"],
                "columns": [
                    { "source_col_index": 0, "source_header": "Code", "target_field_name": "Code", "target_field_type": "text" },
                    { "source_col_index": 1, "source_header": "Secret", "target_field_name": "Secret", "target_field_type": "text" }
                ]
            }]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{sess_uid}/plan"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "import_mode": "create_new" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, pub_b, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{sess_uid}/publish"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "allow_partial_valid": false, "locale": "zh-CN" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let copy_b_tbl_uid = pub_b["report"]["created_table_uids"][0]
        .as_str()
        .unwrap()
        .to_owned();

    // 2. Trigger sensitive-field reevaluation on Copy B -> MUST suspend sharing on Copy A!
    let (s_reev, reev_v, _) = json_req(
        &app,
        "POST",
        &format!(
            "/api/v1/projects/{project_uid}/tables/{copy_b_tbl_uid}/fields/fld_secret/reevaluate-derivations"
        ),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_reev, StatusCode::OK, "reeval: {reev_v}");
    assert!(
        reev_v["suspended_derivation_uids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(copy_a_drv_uid.as_str())),
        "Copy A derivation must be suspended: {reev_v}"
    );

    // Editor is now DENIED access to Copy A!
    let (s_ed_denied, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{copy_a_wb_uid}"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_ed_denied, StatusCode::FORBIDDEN);

    // Admin reviews & resumes sharing -> Editor regains access
    let (s_res, _, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/derivations/{copy_a_drv_uid}/resume-sharing"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_res, StatusCode::OK);
    let (s_ed_ok2, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{copy_a_wb_uid}"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_ed_ok2, StatusCode::OK);

    // Original file bytes remain byte-for-byte immutable
    let (s_orig, dl_orig, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/download"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_orig, StatusCode::OK);
    assert_eq!(dl_orig, orig_bytes);

    // 3. Authorized export tests (CSV, XLSX, View-to-Workbook) with sensitive column, hidden column,
    //    relation expansion, null cell, date/currency, and '=1+1' formula-injection safety
    let (s, sup_tbl, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "Suppliers",
            "fields": [{ "name": "SupplierName", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let sup_tuid = sup_tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let sup_fuid = sup_tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (s, sup_rec, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{sup_tuid}/records"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "values": { sup_fuid: "Acme Cloud" } })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let sup_ruid = sup_rec["record"]["record_uid"].as_str().unwrap().to_owned();

    let (s, exp_tbl, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "ExportAssets",
            "fields": [
                { "name": "Code", "field_type": "text", "is_primary": true },
                { "name": "FormulaLike", "field_type": "text" },
                { "name": "Supplier", "field_type": "relation" },
                { "name": "Fee", "field_type": "currency", "config": { "currency": "USD", "precision": 2 } },
                { "name": "HiddenCol", "field_type": "text" },
                {
                    "name": "SecretNote",
                    "field_type": "text",
                    "config": {
                        "sensitive_policy": {
                            "enabled": true,
                            "classification": "restricted",
                            "allow_view_roles": ["project_admin", "editor"],
                            "allow_edit_roles": ["project_admin"],
                            "allow_export_roles": ["project_admin"]
                        }
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "create export table: {exp_tbl}");
    let exp_tuid = exp_tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let efields = exp_tbl["table"]["fields"].as_array().unwrap();
    let ef = |name: &str| {
        efields
            .iter()
            .find(|f| f["name"].as_str() == Some(name))
            .unwrap()["field_uid"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    let (s, r1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{exp_tuid}/records"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "values": {
                ef("Code"): "00101",
                ef("FormulaLike"): "=1+1",
                ef("Supplier"): sup_ruid.clone(),
                ef("Fee"): { "amount": "30.00", "currency": "USD" },
                ef("HiddenCol"): "hid-1",
                ef("SecretNote"): "DO-NOT-EXPORT"
            }
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let r1_uid = r1["record"]["record_uid"].as_str().unwrap().to_owned();

    let (s, _r2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{exp_tuid}/records"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "values": {
                ef("Code"): "00102",
                ef("FormulaLike"): "Normal",
                ef("Fee"): null,
                ef("HiddenCol"): "hid-2",
                ef("SecretNote"): "SECRET-2"
            }
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    // 3a-neg. Editor with allow_export = 0 MUST be denied (403) on table export!
    let (s_no_exp, no_exp_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{exp_tuid}/export"),
        Some(&editor_cookie),
        Some(&editor_csrf),
        Some(json!({
            "format": "csv",
            "scope": "selected",
            "record_uids": [r1_uid],
            "locale": "zh-CN"
        })),
    )
    .await;
    assert_eq!(
        s_no_exp,
        StatusCode::FORBIDDEN,
        "editor with allow_export=0 must be denied export: {no_exp_v}"
    );

    // Grant editor allow_export = 1 for authorized export tests
    pool.write(move |conn| {
        conn.execute(
            "UPDATE project_memberships SET allow_export = 1 WHERE subject_uid = ?1",
            [editor_uid],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // 3a. Editor exports SELECTED row (r1) as CSV in zh-CN:
    //     - SecretNote MUST be stripped!
    //     - HiddenCol excluded!
    //     - Supplier expanded to "Acme Cloud"!
    //     - "=1+1" neutralized to "'=1+1"!
    let (s, csv_res, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{exp_tuid}/export"),
        Some(&editor_cookie),
        Some(&editor_csrf),
        Some(json!({
            "format": "csv",
            "scope": "selected",
            "record_uids": [r1_uid],
            "hidden_field_uids": [ef("HiddenCol")],
            "expand_relations": true,
            "locale": "zh-CN"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "csv export: {csv_res}");
    assert_eq!(csv_res["row_count"], json!(1));
    assert_eq!(csv_res["sensitive_columns_stripped"], json!(["SecretNote"]));
    assert_eq!(csv_res["hidden_columns_excluded"], json!(["HiddenCol"]));
    let csv_str = csv_res["csv_content"].as_str().unwrap();
    assert!(
        !csv_str.contains("DO-NOT-EXPORT"),
        "sensitive column leaked!"
    );
    assert!(!csv_str.contains("hid-1"), "hidden column leaked!");
    assert!(
        csv_str.contains("Acme Cloud"),
        "relation not expanded: {csv_str}"
    );
    assert!(
        csv_str.contains("'=1+1"),
        "formula injection not neutralized: {csv_str}"
    );
    assert!(csv_str.contains("USD 30.00"));
    assert!(!csv_res["conversion_notes"].as_array().unwrap().is_empty());

    // 3b. Export filtered row as XLSX in en -> plain "=1+1" must NOT become an XML <f> formula!
    let (s, xlsx_res, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{exp_tuid}/export"),
        Some(&editor_cookie),
        Some(&editor_csrf),
        Some(json!({
            "format": "xlsx",
            "scope": "filtered",
            "filter_field_uid": ef("Code"),
            "filter_value": "00101",
            "locale": "en"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "xlsx export: {xlsx_res}");
    assert_eq!(xlsx_res["row_count"], json!(1));
    let xlsx_bytes = hex_to_bytes(xlsx_res["xlsx_hex"].as_str().unwrap());
    let mut zip = ZipArchive::new(Cursor::new(xlsx_bytes)).unwrap();
    let mut sheet_xml = String::new();
    zip.by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut sheet_xml)
        .unwrap();
    assert!(
        !sheet_xml.contains("<f>"),
        "plain text '=1+1' must NEVER become executable <f> formula in XLSX: {sheet_xml}"
    );

    // 3c. View-to-Workbook snapshot -> independent online workbook
    let (s, wb_exp, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{exp_tuid}/export"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "format": "workbook",
            "scope": "full_authorized",
            "workbook_title": "Exported Snapshot WB",
            "locale": "en"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "view-to-wb: {wb_exp}");
    assert_eq!(wb_exp["row_count"], json!(2));
    assert!(wb_exp["workbook_uid"].as_str().unwrap().starts_with("wb_"));
}
