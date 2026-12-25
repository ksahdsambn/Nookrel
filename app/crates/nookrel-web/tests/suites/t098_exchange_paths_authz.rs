//! T098 integration tests:
//! - Archive-only & open-in-workbook paths from immutable uploaded originals
//! - Separate authorization for original, preview, and unsanitized copies (default uploader + admin only)
//! - Sharing a derived copy never exposes the original
//! - Same original can derive multiple targets while preserving source lineage & original checksum
//! - Structured-table import session saves target & source without publishing; cancelling creates zero tables/records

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
    let tmp = TempDirGuard::new("t098");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t098"),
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

fn build_sample_xlsx() -> Vec<u8> {
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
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
      <c r="B1" t="inlineStr"><is><t>MonthlyUSD</t></is></c>
      <c r="C1" t="inlineStr"><is><t>AnnualUSD</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>00101</t></is></c>
      <c r="B2"><v>30</v></c>
      <c r="C2"><f>B2*12</f><v>360</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>00102</t></is></c>
      <c r="B3"><v>45.5</v></c>
      <c r="C3"><f>B3*12</f><v>546</v></c>
    </row>
  </sheetData>
</worksheet>"#,
    )
    .unwrap();

    zw.finish().unwrap();
    buf.into_inner()
}

#[tokio::test]
async fn t098_archive_workbook_import_session_and_separate_authz() {
    let (app, _tmp) = make_app().await;

    // 1. Bootstrap root admin and login
    let (s, boot, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t098",
            "team_name": "Nookrel T098 Team",
            "admin_username": "admin98",
            "admin_password": "AdminPassword#2026!"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "bootstrap: {boot}");

    let (s, la, cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "admin98",
            "password": "AdminPassword#2026!"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "login admin: {la}");
    let admin_cookie = cookies.join("; ");
    let admin_csrf = la["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create a second member (editor_b) who is NOT the uploader and NOT an admin
    let (s, u2, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "username": "editor98",
            "password": "EditorPassword#2026!"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "create editor: {u2}");
    let editor_uid = u2["user_uid"].as_str().unwrap().to_owned();

    // Login as editor98
    let (s, l2, c2) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "editor98",
            "password": "EditorPassword#2026!"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "login editor: {l2}");
    let editor_cookie = c2.join("; ");

    // 3. Create project and add editor98 as project editor
    let (s, proj, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "T098 Exchange Project" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "create project: {proj}");
    let project_uid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (s, mem, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/members"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": editor_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "add member: {mem}");

    // 4. Upload immutable XLSX original as admin
    let xlsx_bytes = build_sample_xlsx();
    let uploaded = upload_bytes(
        &app,
        &project_uid,
        &admin_cookie,
        &admin_csrf,
        "assets.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        &xlsx_bytes,
    )
    .await;
    let file_uid = uploaded["file_uid"].as_str().unwrap().to_owned();
    let version_uid = uploaded["version_uid"].as_str().unwrap().to_owned();
    let orig_sha256 = uploaded["sha256_hex"].as_str().unwrap().to_owned();
    assert!(!orig_sha256.is_empty());

    // 5. Path 1: Archive-only registers default uploader_and_admin policy
    let (s, arch, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/archive-only"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "archive-only: {arch}");
    assert_eq!(arch["sha256_hex"].as_str(), Some(orig_sha256.as_str()));
    assert_eq!(
        arch["policy"]["original_access"].as_str(),
        Some("uploader_and_admin")
    );
    assert_eq!(
        arch["policy"]["preview_access"].as_str(),
        Some("uploader_and_admin")
    );
    assert_eq!(
        arch["policy"]["unsanitized_copy_access"].as_str(),
        Some("uploader_and_admin")
    );

    // 6. Verify non-uploader non-admin project editor CANNOT download original or read preview/policy
    let (s_dl, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/download"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        s_dl,
        StatusCode::FORBIDDEN,
        "editor must not download restricted original"
    );

    let (s_prev, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/preview"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        s_prev,
        StatusCode::FORBIDDEN,
        "editor must not preview restricted original"
    );

    let (s_pol, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/exchange-policy"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_pol, StatusCode::FORBIDDEN);

    // 7. Path 2: Open original as editable workbook copy
    let (s, wb_res, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/open-workbook"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "title": "Assets Copy WB" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "open-workbook: {wb_res}");
    let wb_uid = wb_res["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sheet_uid = wb_res["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let drv_uid = wb_res["derivation"]["derivation_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(wb_res["source_sha256"].as_str(), Some(orig_sha256.as_str()));
    assert_eq!(
        wb_res["derivation"]["copy_access"].as_str(),
        Some("uploader_and_admin")
    );

    // Editor still cannot read unsanitized workbook copy before explicit sharing
    let (s_wb_deny, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        s_wb_deny,
        StatusCode::FORBIDDEN,
        "unsanitized workbook copy must default to uploader_and_admin"
    );

    // Uploader can acquire lease and edit workbook copy
    let (s_lease, lease_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_lease, StatusCode::OK, "acquire lease: {lease_v}");

    let (s_patch, patch_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "expected_version": wb_res["workbook"]["current_version"],
            "patches": [{ "sheet_uid": sheet_uid, "row": 1, "col": 1, "raw": "50" }]
        })),
    )
    .await;
    assert_eq!(s_patch, StatusCode::OK, "edit workbook copy: {patch_v}");

    // Share ONLY the workbook derivation with project members; original must remain private
    let (s_share, share_v, _) = json_req(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{project_uid}/derivations/{drv_uid}/access"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "copy_access": "project_members", "is_sanitized": true })),
    )
    .await;
    assert_eq!(s_share, StatusCode::OK, "share derivation: {share_v}");

    let (s_wb_ok, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        s_wb_ok,
        StatusCode::OK,
        "editor can now read shared workbook copy"
    );

    let (s_orig_still_deny, _, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/download"),
        Some(&editor_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        s_orig_still_deny,
        StatusCode::FORBIDDEN,
        "sharing derived workbook must NEVER expose original"
    );

    // Original download by admin is byte-for-byte unchanged
    let (s_admin_dl, dl_bytes, _) = raw_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/download"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_admin_dl, StatusCode::OK);
    assert_eq!(dl_bytes, xlsx_bytes, "original bytes must remain immutable");

    // 8. Path 3: Create structured-table import session from the SAME original without publishing
    let (s_sess, sess_v, _) = json_req(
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
            "target_table_name": "Imported Assets"
        })),
    )
    .await;
    assert_eq!(
        s_sess,
        StatusCode::CREATED,
        "create import session: {sess_v}"
    );
    let session_uid = sess_v["session_uid"].as_str().unwrap().to_owned();
    assert_eq!(sess_v["status"].as_str(), Some("draft"));
    assert_eq!(
        sess_v["source_version_uid"].as_str(),
        Some(version_uid.as_str())
    );
    assert_eq!(sess_v["source_sha256"].as_str(), Some(orig_sha256.as_str()));

    // Verify ZERO structured tables created
    let (s_tbls, tbls_v, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_tbls, StatusCode::OK);
    assert_eq!(tbls_v["tables"].as_array().unwrap().len(), 0);

    // Update target selection before cancelling
    let (s_upd, upd_v, _) = json_req(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "target_mode": "new_table",
            "target_table_name": "Renamed Import Draft"
        })),
    )
    .await;
    assert_eq!(s_upd, StatusCode::OK, "update session target: {upd_v}");
    assert_eq!(
        upd_v["target_table_name"].as_str(),
        Some("Renamed Import Draft")
    );

    // Cancel session -> zero tables & zero records created
    let (s_cancel, cancel_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/cancel"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_cancel, StatusCode::OK, "cancel session: {cancel_v}");
    assert_eq!(cancel_v["status"].as_str(), Some("cancelled"));
    assert!(cancel_v["cancelled_at_ms"].as_i64().is_some());

    let (s_tbls2, tbls_v2, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_tbls2, StatusCode::OK);
    assert_eq!(
        tbls_v2["tables"].as_array().unwrap().len(),
        0,
        "cancelling import session must produce zero tables"
    );

    // 9. Verify policy & derivations list shows all 3 lineage targets from the same original
    let (s_lin, lin_v, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/files/{file_uid}/exchange-policy"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s_lin, StatusCode::OK, "lineage: {lin_v}");
    let drvs = lin_v["derivations"].as_array().unwrap();
    assert_eq!(drvs.len(), 3);
    assert!(
        drvs.iter()
            .all(|d| d["source_sha256"].as_str() == Some(orig_sha256.as_str()))
    );
}
