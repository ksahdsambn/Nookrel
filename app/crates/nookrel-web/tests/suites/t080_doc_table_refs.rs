//! T080 integration tests: Document Live & Fixed-Version Snapshot References to Table Records & Views,
//! stale snapshot detection & refresh, T064 sensitive-column read redaction & export blocking
//! (for BOTH live and snapshot refs across Markdown, DOCX, and PDF), personal-view ownership
//! isolation, project membership revocation, and cross-project isolation.

use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Cursor, Read};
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

async fn make_app() -> (axum::Router, Arc<AppServices>, TempDirGuard) {
    let tmp = TempDirGuard::new("t080");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t080"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "localhost:8080")
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let req = if let Some(v) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let hdrs = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await.unwrap();
    (st, hdrs, bytes.to_vec())
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, String, Value) {
    let (st, hdrs, bytes) = send_raw(app, method, uri, cookie, csrf, body).await;
    let set_cookie = hdrs
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .next()
        .and_then(|s| s.split(';').next())
        .map(str::to_owned);
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (st, set_cookie, raw, val)
}

async fn login_user(app: &axum::Router, username: &str) -> (String, String) {
    let (st, ck, _, body) = send_json(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": username, "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login {username} failed: {body}");
    (ck.unwrap(), body["csrf_token"].as_str().unwrap().to_owned())
}

fn extract_docx_document_xml(bytes: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid docx zip");
    let mut doc_xml = String::new();
    archive
        .by_name("word/document.xml")
        .expect("word/document.xml exists")
        .read_to_string(&mut doc_xml)
        .expect("read document.xml");
    doc_xml
}

/// Decode text rendered into Nookrel's Type0 Identity-H PDF 1.4 output using its `/ToUnicode` CMap.
fn decode_nookrel_pdf_text(pdf_bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(pdf_bytes);
    let mut cid_map: HashMap<u16, String> = HashMap::new();
    let mut in_bfchar = false;
    for line in s.lines() {
        let t = line.trim();
        if t.ends_with("beginbfchar") {
            in_bfchar = true;
            continue;
        }
        if t == "endbfchar" {
            in_bfchar = false;
            continue;
        }
        if in_bfchar {
            let parts: Vec<&str> = t.split_whitespace().collect();
            if parts.len() == 2
                && let (Some(c_hex), Some(u_hex)) = (
                    parts[0].strip_prefix('<').and_then(|x| x.strip_suffix('>')),
                    parts[1].strip_prefix('<').and_then(|x| x.strip_suffix('>')),
                )
                && let Ok(cid) = u16::from_str_radix(c_hex, 16)
            {
                let mut u16s = Vec::new();
                let mut i = 0;
                while i + 4 <= u_hex.len() {
                    if let Ok(unit) = u16::from_str_radix(&u_hex[i..i + 4], 16) {
                        u16s.push(unit);
                    }
                    i += 4;
                }
                if let Ok(decoded) = String::from_utf16(&u16s) {
                    cid_map.insert(cid, decoded);
                }
            }
        }
    }

    let mut out = String::new();
    for line in s.lines() {
        if let Some(start) = line.find("Tm <")
            && let Some(end) = line[start + 4..].find("> Tj")
        {
            let hex = &line[start + 4..start + 4 + end];
            let mut i = 0;
            while i + 4 <= hex.len() {
                if let Ok(cid) = u16::from_str_radix(&hex[i..i + 4], 16)
                    && let Some(ch) = cid_map.get(&cid)
                {
                    out.push_str(ch);
                }
                i += 4;
            }
            out.push('\n');
        }
    }
    out
}

fn find_ref<'a>(list: &'a Value, ref_uid: &str) -> &'a Value {
    list["table_refs"]
        .as_array()
        .expect("table_refs array")
        .iter()
        .find(|r| r["ref_uid"].as_str() == Some(ref_uid))
        .unwrap_or_else(|| panic!("ref {ref_uid} not found in {list}"))
}

#[tokio::test]
async fn t080_live_snapshot_refs_staleness_refresh_sensitive_export_blocking_and_revocation() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team admin + editor + viewer
    let (st, _, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t080",
            "team_name": "Nookrel T080 Team",
            "admin_username": "admin80",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (admin_c, admin_csrf) = login_user(&app, "admin80").await;

    let mut uids = Vec::new();
    for uname in ["editor80", "viewer80"] {
        let (st, _, _, u) = send_json(
            &app,
            "POST",
            "/api/v1/auth/admin/users",
            Some(&admin_c),
            Some(&admin_csrf),
            Some(json!({ "username": uname, "password": "Password123!@#" })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create {uname}: {u}");
        uids.push(u["user_uid"].as_str().unwrap().to_owned());
    }
    let (editor_uid, viewer_uid) = (uids[0].clone(), uids[1].clone());

    let (st, _, _, p_a) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "T080 Project A" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid_a = p_a["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _, p_b) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "name": "T080 Project B" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid_b = p_b["project"]["project_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&editor_uid, "editor"), (&viewer_uid, "viewer")] {
        let (st, _, _, resp) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid_a}/members"),
            Some(&admin_c),
            Some(&admin_csrf),
            Some(json!({ "subject_kind": "human", "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add member {role}: {resp}");
    }

    let (editor_c, _editor_csrf) = login_user(&app, "editor80").await;
    let (viewer_c, _viewer_csrf) = login_user(&app, "viewer80").await;

    // 2. Create `Assets` table with `name`, `cost` (currency), and `secret_key` (T064 sensitive)
    let (st, _, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "name": "Assets",
            "fields": [
                { "name": "Name", "field_type": "text", "is_primary": true, "is_required": true },
                { "name": "Cost", "field_type": "currency", "config": { "scale": 2, "default_currency": "USD" } },
                { "name": "Secret Key", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_name = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_cost = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_secret = fields[2]["field_uid"].as_str().unwrap().to_owned();

    // Configure T064 sensitive_policy on `secret_key`:
    // - `project_admin` & `editor` can VIEW
    // - ONLY `project_admin` can EDIT and EXPORT
    let (st, _, _, pol_resp) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/fields/{f_secret}"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "config": {
                "sensitive_policy": {
                    "enabled": true,
                    "classification": "restricted",
                    "allow_view_roles": ["project_admin", "editor"],
                    "allow_edit_roles": ["project_admin"],
                    "allow_export_roles": ["project_admin"],
                    "allow_outbound": false,
                    "allow_model": false,
                    "allow_agent": false
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "set sensitive_policy: {pol_resp}");

    // Create shared saved view `Active Assets`
    let (st, _, _, v_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/views"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "name": "Active Assets",
            "view_type": "grid",
            "scope": "shared",
            "config": {}
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create view: {v_resp}");
    let view_uid = v_resp["view"]["view_uid"].as_str().unwrap().to_owned();

    // Create record A1
    let (st, _, _, r1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Node-1",
                f_cost.clone(): { "amount": "30.00", "currency": "USD" },
                f_secret.clone(): "TOPSECRET-888"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create rec A1: {r1}");
    let rec1_uid = r1["record"]["record_uid"].as_str().unwrap().to_owned();

    // Create document `Report Q1`
    let (st, _, _, doc1) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "title": "Report Q1",
            "blocks": [
                {
                    "block_type": "paragraph",
                    "attrs": {},
                    "content": [{ "type": "text", "text": "Quarterly infrastructure asset summary." }]
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create doc1: {doc1}");
    let doc1_uid = doc1["document"]["doc_uid"].as_str().unwrap().to_owned();

    // 3. Insert 4 refs into `Report Q1` (non-sensitive fields `name`, `cost`):
    //    (1) Record live, (2) Record snapshot, (3) View live, (4) View snapshot
    let (st, _, _, ref_rec_live) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "target_kind": "record",
            "table_uid": &tuid,
            "target_uid": &rec1_uid,
            "ref_mode": "live",
            "field_uids": [&f_name, &f_cost]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create record live ref: {ref_rec_live}"
    );
    let ref_rec_live_uid = ref_rec_live["table_ref"]["ref_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        ref_rec_live["table_ref"]["block_uid"]
            .as_str()
            .unwrap()
            .starts_with("blk_tref_"),
        "missing block_uid should auto-generate blk_tref_*: {ref_rec_live}"
    );

    let (st, _, _, ref_rec_snap) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "block_uid": "blk_rec_snap_1",
            "target_kind": "record",
            "table_uid": &tuid,
            "target_uid": &rec1_uid,
            "ref_mode": "snapshot",
            "field_uids": [&f_name, &f_cost]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create record snapshot ref: {ref_rec_snap}"
    );
    let ref_rec_snap_uid = ref_rec_snap["table_ref"]["ref_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _, ref_view_live) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "block_uid": "blk_view_live_1",
            "target_kind": "view",
            "table_uid": &tuid,
            "target_uid": &view_uid,
            "ref_mode": "live",
            "field_uids": [&f_name, &f_cost]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create view live ref: {ref_view_live}"
    );
    let ref_view_live_uid = ref_view_live["table_ref"]["ref_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _, ref_view_snap) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "block_uid": "blk_view_snap_1",
            "target_kind": "view",
            "table_uid": &tuid,
            "target_uid": &view_uid,
            "ref_mode": "snapshot",
            "field_uids": [&f_name, &f_cost]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create view snapshot ref: {ref_view_snap}"
    );
    let ref_view_snap_uid = ref_view_snap["table_ref"]["ref_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Verify initial GET /api/v1/docs/{duid}/table-refs returns all 4 fresh with Node-1 / 30.00
    let (st, _, _, refs_v1) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list initial refs: {refs_v1}");
    assert_eq!(refs_v1["table_refs"].as_array().unwrap().len(), 4);
    for r in refs_v1["table_refs"].as_array().unwrap() {
        assert_eq!(r["status"], "ok");
        assert_eq!(r["source_updated"], false);
    }
    let rl1 = find_ref(&refs_v1, &ref_rec_live_uid);
    assert_eq!(rl1["data"]["values"][&f_name], "Node-1");
    assert_eq!(rl1["data"]["values"][&f_cost]["amount"], "30.00");
    let vl1 = find_ref(&refs_v1, &ref_view_live_uid);
    assert_eq!(vl1["data"]["view_name"], "Active Assets");
    assert_eq!(vl1["data"]["row_count"], 1);

    // Verify doc_links backlink mirroring works
    let (st, _, _, bl) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/backlinks?target_type=record&target_uid={rec1_uid}"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        bl["backlinks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["source_doc_uid"].as_str() == Some(doc1_uid.as_str())),
        "expected mirrored doc_links backlink: {bl}"
    );

    // 4. Update A1 -> Node-1-Updated / USD 45.00, and add A2 -> Node-2 / USD 12.50
    let (st, _, _, upd) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records/{rec1_uid}"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Node-1-Updated",
                f_cost.clone(): { "amount": "45.00", "currency": "USD" }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "update A1: {upd}");

    let (st, _, _, r2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/records"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "values": {
                f_name.clone(): "Node-2",
                f_cost.clone(): { "amount": "12.50", "currency": "USD" }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create A2: {r2}");

    // Re-fetch table-refs: live updated immediately, snapshots frozen + flagged source_updated=true!
    let (st, _, _, refs_v2) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let rl2 = find_ref(&refs_v2, &ref_rec_live_uid);
    assert_eq!(rl2["status"], "ok");
    assert_eq!(rl2["source_updated"], false);
    assert_eq!(rl2["data"]["values"][&f_name], "Node-1-Updated");
    assert_eq!(rl2["data"]["values"][&f_cost]["amount"], "45.00");

    let rs2 = find_ref(&refs_v2, &ref_rec_snap_uid);
    assert_eq!(rs2["status"], "ok");
    assert_eq!(rs2["source_updated"], true);
    assert!(
        rs2["current_source_version"].as_i64().unwrap() > rs2["source_version"].as_i64().unwrap(),
        "snapshot current_source_version must exceed frozen source_version: {rs2}"
    );
    assert_eq!(rs2["data"]["values"][&f_name], "Node-1");
    assert_eq!(rs2["data"]["values"][&f_cost]["amount"], "30.00");

    let vl2 = find_ref(&refs_v2, &ref_view_live_uid);
    assert_eq!(vl2["status"], "ok");
    assert_eq!(vl2["source_updated"], false);
    assert_eq!(vl2["data"]["row_count"], 2);
    let vl2_names: Vec<&str> = vl2["data"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["values"][&f_name].as_str())
        .collect();
    assert_eq!(vl2_names, vec!["Node-1-Updated", "Node-2"]);

    let vs2 = find_ref(&refs_v2, &ref_view_snap_uid);
    assert_eq!(vs2["status"], "ok");
    assert_eq!(vs2["source_updated"], true);
    assert_eq!(vs2["data"]["row_count"], 1);
    assert_eq!(vs2["data"]["rows"][0]["values"][&f_name], "Node-1");

    // 5. Authorized Admin export to Markdown, DOCX, and PDF ALL succeed (200 OK) and contain BOTH
    //    live ("Node-1-Updated", "45.00", "Node-2") AND frozen snapshot ("Node-1", "30.00")!
    let (st, _, _, md_resp) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/export/markdown"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "admin md export failed: {md_resp}");
    let md_text = md_resp["export"]["markdown"].as_str().unwrap();
    assert!(
        md_text.contains("Node-1-Updated"),
        "md missing live value: {md_text}"
    );
    assert!(md_text.contains("45.00"), "md missing live cost: {md_text}");
    assert!(
        md_text.contains("Node-2"),
        "md missing live view row 2: {md_text}"
    );
    assert!(
        md_text.contains("Node-1"),
        "md missing snapshot value: {md_text}"
    );
    assert!(
        md_text.contains("30.00"),
        "md missing snapshot cost: {md_text}"
    );

    let (st, _, docx_bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/export/docx"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "admin docx export failed");
    let docx_xml = extract_docx_document_xml(&docx_bytes);
    assert!(
        docx_xml.contains("Node-1-Updated"),
        "docx missing live value"
    );
    assert!(docx_xml.contains("45.00"), "docx missing live cost");
    assert!(docx_xml.contains("Node-2"), "docx missing live view row 2");
    assert!(docx_xml.contains("30.00"), "docx missing snapshot cost");

    let (st, _, pdf_bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/export/pdf"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "admin pdf export failed");
    assert!(pdf_bytes.starts_with(b"%PDF-1.4"));
    let pdf_text = decode_nookrel_pdf_text(&pdf_bytes);
    assert!(
        pdf_text.contains("Node-1-Updated"),
        "pdf missing live value: {pdf_text}"
    );
    assert!(
        pdf_text.contains("45.00"),
        "pdf missing live cost: {pdf_text}"
    );
    assert!(
        pdf_text.contains("Node-2"),
        "pdf missing live view row 2: {pdf_text}"
    );
    assert!(
        pdf_text.contains("30.00"),
        "pdf missing snapshot cost: {pdf_text}"
    );

    // 6. Refresh record snapshot ref -> now shows Node-1-Updated / 45.00 and source_updated=false
    let (st, _, _, refreshed) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs/{ref_rec_snap_uid}/refresh"),
        Some(&admin_c),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "refresh snapshot: {refreshed}");
    assert_eq!(refreshed["table_ref"]["source_updated"], false);
    assert_eq!(
        refreshed["table_ref"]["data"]["values"][&f_name],
        "Node-1-Updated"
    );
    assert_eq!(
        refreshed["table_ref"]["data"]["values"][&f_cost]["amount"],
        "45.00"
    );

    // 7. Create & delete a temporary ref to verify DELETE route
    let (st, _, _, temp_ref) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "target_kind": "record",
            "table_uid": &tuid,
            "target_uid": &rec1_uid,
            "ref_mode": "live",
            "field_uids": [&f_name]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let temp_ref_uid = temp_ref["table_ref"]["ref_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _, _, del_resp) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/docs/{doc1_uid}/table-refs/{temp_ref_uid}"),
        Some(&admin_c),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete ref failed: {del_resp}");
    assert_eq!(del_resp["deleted_ref_uid"], temp_ref_uid);

    // 8. Sensitive Export Blocking (BOTH live AND snapshot!)
    let (st, _, _, doc2) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "title": "Sensitive Report",
            "blocks": [
                {
                    "block_type": "paragraph",
                    "attrs": {},
                    "content": [{ "type": "text", "text": "Contains sensitive key references." }]
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let doc2_uid = doc2["document"]["doc_uid"].as_str().unwrap().to_owned();

    // Admin inserts BOTH a live ref AND a snapshot ref including `secret_key`
    for mode in ["live", "snapshot"] {
        let (st, _, _, r) = send_json(
            &app,
            "POST",
            &format!("/api/v1/docs/{doc2_uid}/table-refs"),
            Some(&admin_c),
            Some(&admin_csrf),
            Some(json!({
                "target_kind": "record",
                "table_uid": &tuid,
                "target_uid": &rec1_uid,
                "ref_mode": mode,
                "field_uids": []
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "insert sensitive {mode} ref: {r}");
        assert_eq!(r["table_ref"]["data"]["values"][&f_secret], "TOPSECRET-888");
    }

    // 8a. Admin HAS export role -> preflight allowed=true, MD/DOCX/PDF all 200 OK
    let (st, _, _, pre_adm) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc2_uid}/table-refs/export-preflight"),
        Some(&admin_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        pre_adm["preflight"]["allowed"], true,
        "admin preflight: {pre_adm}"
    );
    for exp_path in ["export/markdown", "export/docx", "export/pdf"] {
        let (st, _, _) = send_raw(
            &app,
            "GET",
            &format!("/api/v1/docs/{doc2_uid}/{exp_path}"),
            Some(&admin_c),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "admin {exp_path} must succeed");
    }

    // 8b. Editor can VIEW `secret_key`, but CANNOT EXPORT -> BOTH live AND snapshot blocked!
    let (st, _, _, pre_ed) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc2_uid}/table-refs/export-preflight"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        pre_ed["preflight"]["allowed"], false,
        "editor preflight: {pre_ed}"
    );
    let blocked_ed = pre_ed["preflight"]["blocked_refs"].as_array().unwrap();
    assert_eq!(
        blocked_ed.len(),
        2,
        "both live and snapshot must be blocked: {pre_ed}"
    );
    assert!(
        blocked_ed
            .iter()
            .all(|b| b["reason"] == "unauthorized_sensitive_field"),
        "expected unauthorized_sensitive_field: {pre_ed}"
    );
    assert!(blocked_ed.iter().any(|b| b["ref_mode"] == "live"));
    assert!(blocked_ed.iter().any(|b| b["ref_mode"] == "snapshot"));

    for exp_path in ["export/markdown", "export/docx", "export/pdf"] {
        let (st, _, raw, val) = send_json(
            &app,
            "GET",
            &format!("/api/v1/docs/{doc2_uid}/{exp_path}"),
            Some(&editor_c),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "editor {exp_path} must be 403: {raw}"
        );
        assert_eq!(val["code"], "EXPORT_REF_UNAUTHORIZED");
        assert!(
            !raw.contains("TOPSECRET-888"),
            "secret leaked in {exp_path}: {raw}"
        );
    }

    // 8c. Viewer has NO view/export role on `secret_key`:
    //     - GET /table-refs strips `secret_key` from BOTH live AND snapshot (ZERO TOPSECRET-888!)
    //     - All 3 export endpoints return 403 FORBIDDEN!
    let (st, _, raw_vw, vw_refs) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc2_uid}/table-refs"),
        Some(&viewer_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "viewer list refs: {raw_vw}");
    assert!(
        !raw_vw.contains("TOPSECRET-888"),
        "secret leaked to viewer read: {raw_vw}"
    );
    for r in vw_refs["table_refs"].as_array().unwrap() {
        assert_eq!(r["status"], "ok");
        assert!(r["data"]["values"].get(&f_secret).is_none());
        let redacted: Vec<&str> = r["redacted_field_uids"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            redacted.contains(&f_secret.as_str()),
            "expected f_secret redacted: {r}"
        );
    }
    for exp_path in ["export/markdown", "export/docx", "export/pdf"] {
        let (st, _, raw, val) = send_json(
            &app,
            "GET",
            &format!("/api/v1/docs/{doc2_uid}/{exp_path}"),
            Some(&viewer_c),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "viewer {exp_path} must be 403: {raw}"
        );
        assert_eq!(val["code"], "EXPORT_REF_UNAUTHORIZED");
        assert!(
            !raw.contains("TOPSECRET-888"),
            "secret leaked to viewer {exp_path}: {raw}"
        );
    }

    // 9. Personal view ownership isolation: admin's personal view ref is unauthorized to editor
    let (st, _, _, pv_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/tables/{tuid}/views"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "name": "Admin Private View",
            "view_type": "grid",
            "scope": "personal",
            "config": {}
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create personal view: {pv_resp}");
    let pview_uid = pv_resp["view"]["view_uid"].as_str().unwrap().to_owned();

    let (st, _, _, doc3) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/docs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "title": "Personal View Ref Doc", "blocks": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let doc3_uid = doc3["document"]["doc_uid"].as_str().unwrap().to_owned();

    let (st, _, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc3_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "target_kind": "view",
            "table_uid": &tuid,
            "target_uid": &pview_uid,
            "ref_mode": "snapshot",
            "field_uids": [&f_name]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, raw_pv_ed, ed_pv_refs) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc3_uid}/table-refs"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ed_pv_refs["table_refs"][0]["status"], "unauthorized");
    assert!(ed_pv_refs["table_refs"][0]["data"].is_null());
    assert!(
        !raw_pv_ed.contains("Node-1-Updated"),
        "personal view snapshot leaked: {raw_pv_ed}"
    );

    let (st, _, _, pre_pv_ed) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc3_uid}/table-refs/export-preflight"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pre_pv_ed["preflight"]["allowed"], false);
    assert_eq!(
        pre_pv_ed["preflight"]["blocked_refs"][0]["reason"],
        "unauthorized_source"
    );

    // 10. Project Revocation Test:
    //     First verify editor CAN read & export Report Q1 (non-sensitive live & snapshot refs),
    //     then revoke editor's project membership -> read & all 3 exports IMMEDIATELY fail with ZERO leak!
    let (st, _, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&editor_c),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "editor should read non-sensitive Report Q1 before revocation"
    );
    for exp_path in ["export/markdown", "export/docx", "export/pdf"] {
        let (st, _, _) = send_raw(
            &app,
            "GET",
            &format!("/api/v1/docs/{doc1_uid}/{exp_path}"),
            Some(&editor_c),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "editor {exp_path} should succeed before revocation"
        );
    }

    // Revoke editor's project membership
    let (st, _, _, rem) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_a}/members/remove"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "subject_uid": &editor_uid })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "remove editor membership: {rem}");

    for path in ["table-refs", "export/markdown", "export/docx", "export/pdf"] {
        let (st, _, bytes) = send_raw(
            &app,
            "GET",
            &format!("/api/v1/docs/{doc1_uid}/{path}"),
            Some(&editor_c),
            None,
            None,
        )
        .await;
        assert!(
            st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND,
            "revoked editor {path} must fail 403/404, got {st}"
        );
        let body_str = String::from_utf8_lossy(&bytes);
        assert!(
            !body_str.contains("Node-1") && !body_str.contains("Node-2"),
            "revoked editor {path} leaked record/snapshot text: {body_str}"
        );
    }

    // 11. Cross-project table reference insertion is strictly forbidden (403)
    let (st, _, _, tbl_b) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_b}/tables"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "name": "Project B Table",
            "fields": [{ "name": "Item", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid_b = tbl_b["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_item_b = tbl_b["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _, _, rec_b) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid_b}/tables/{tuid_b}/records"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({ "values": { f_item_b: "Secret B Item" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let rec_b_uid = rec_b["record"]["record_uid"].as_str().unwrap().to_owned();

    let (st, _, _, xproj_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/docs/{doc1_uid}/table-refs"),
        Some(&admin_c),
        Some(&admin_csrf),
        Some(json!({
            "target_kind": "record",
            "table_uid": &tuid_b,
            "target_uid": &rec_b_uid,
            "ref_mode": "live",
            "field_uids": []
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "cross-project table ref must be 403 Forbidden: {xproj_resp}"
    );
}
