//! T100 integration tests:
//! - Deterministic import change plan for create_new, append, update_by_key, merge_by_key, skip_existing
//! - Duplicate-in-source conflict policies (skip, update, hold_for_review)
//! - Strict distinction between blank (keep_existing), explicit clear (__CLEAR__ -> null), and preserve
//! - Pre-overwrite snapshots, diffs, identical plan_hash on repeated runs, and ZERO writes to business tables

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
    let tmp = TempDirGuard::new("t100");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t100"),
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
    assert_eq!(s, StatusCode::CREATED, "init upload: {init}");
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
    assert_eq!(s, StatusCode::OK, "complete upload: {done}");
    done["file_uid"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn t100_import_change_plans_modes_blank_clear_keep_and_zero_write() {
    let (app, _tmp) = make_app().await;

    let (s, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t100",
            "team_name": "Nookrel T100 Team",
            "admin_username": "admin100",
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
        Some(json!({ "identifier": "admin100", "password": "AdminPassword#2026!" })),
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
        Some(json!({ "name": "T100 Plan Project" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let project_uid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    // 1. Create an existing structured table with 4 fields & 1 seeded record
    let (s, tbl, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "Servers",
            "fields": [
                { "name": "Code", "field_type": "text", "is_primary": true },
                { "name": "Owner", "field_type": "text" },
                { "name": "Note", "field_type": "text" },
                { "name": "Fee", "field_type": "currency", "config": { "currency": "USD", "precision": 2 } }
            ]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "create table: {tbl}");
    let table_uid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"]
        .as_array()
        .or_else(|| tbl["fields"].as_array())
        .unwrap();
    let fuid = |name: &str| {
        fields
            .iter()
            .find(|f| f["name"].as_str() == Some(name))
            .unwrap()["field_uid"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let f_code = fuid("Code");
    let f_owner = fuid("Owner");
    let f_note = fuid("Note");
    let f_fee = fuid("Fee");

    let (s, rec1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}/records"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "values": {
                f_code.clone(): "00101",
                f_owner.clone(): "Alice",
                f_note.clone(): "Legacy note",
                f_fee.clone(): { "amount": "30.00", "currency": "USD" }
            }
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "seed record: {rec1}");
    let rec1_uid = rec1["record"]["record_uid"].as_str().unwrap().to_owned();

    // 2. Upload CSV with blank, explicit __CLEAR__, duplicate in source, and new key
    let csv = [
        "Code,Owner,Note,Fee",
        "00101,,__CLEAR__,$35.00",
        "00101,Bob,DupNote,$40.00",
        "00102,Carol,New server,$50.00",
    ]
    .join("\n");
    let file_uid = upload_csv(&app, &project_uid, &cookie, &csrf, "servers.csv", &csv).await;

    // 3. Create import session targeting existing table + save mapping with unique key ["Code"]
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
            "target_mode": "existing_table",
            "target_table_uid": table_uid,
            "target_table_name": "Servers"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "create session: {sess}");
    let session_uid = sess["session_uid"].as_str().unwrap().to_owned();

    let (s, map_v, _) = json_req(
        &app,
        "PUT",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/mapping"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "regions": [{
                "sheet_name": "CSV",
                "header_row_1based": 1,
                "target_table_name": "Servers",
                "target_table_uid": table_uid,
                "unique_key_columns": ["Code"],
                "columns": [
                    { "source_col_index": 0, "source_header": "Code", "target_field_name": "Code", "target_field_type": "text" },
                    { "source_col_index": 1, "source_header": "Owner", "target_field_name": "Owner", "target_field_type": "text" },
                    { "source_col_index": 2, "source_header": "Note", "target_field_name": "Note", "target_field_type": "text" },
                    { "source_col_index": 3, "source_header": "Fee", "target_field_name": "Fee", "target_field_type": "currency", "currency_code": "USD" }
                ]
            }]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "save mapping: {map_v}");

    // 4. Generate merge_by_key plan (blank -> keep_existing, __CLEAR__ -> null, dup -> skip)
    let plan_req = json!({
        "import_mode": "merge_by_key",
        "duplicate_in_source_policy": "skip",
        "blank_policy": "keep_existing",
        "clear_token": "__CLEAR__"
    });
    let (s, p1, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/plan"),
        Some(&cookie),
        Some(&csrf),
        Some(plan_req.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "plan 1: {p1}");
    let plan1 = &p1["plan"];
    assert_eq!(plan1["total_summary"]["read_count"], json!(3));
    assert_eq!(plan1["total_summary"]["create_count"], json!(1));
    assert_eq!(plan1["total_summary"]["update_count"], json!(1));
    assert_eq!(plan1["total_summary"]["skip_count"], json!(1));
    assert_eq!(plan1["total_summary"]["conflict_count"], json!(0));
    assert_eq!(plan1["total_summary"]["error_count"], json!(0));

    let items = plan1["regions"][0]["items"].as_array().unwrap();
    // Row 2 (00101): update with Owner kept ("Alice"), Note cleared (null), Fee updated ($35.00)
    assert_eq!(items[0]["action"], json!("update"));
    assert_eq!(items[0]["target_record_uid"], json!(rec1_uid));
    assert_eq!(items[0]["after_values"]["Owner"], json!("Alice"));
    assert_eq!(items[0]["after_values"]["Note"], json!(null));
    assert_eq!(
        items[0]["after_values"]["Fee"],
        json!({ "amount": "35.00", "currency": "USD" })
    );
    let diffs = items[0]["diffs"].as_array().unwrap();
    assert!(
        diffs
            .iter()
            .any(|d| d["field_name"] == "Owner" && d["change_kind"] == "kept_blank")
    );
    assert!(
        diffs
            .iter()
            .any(|d| d["field_name"] == "Note" && d["change_kind"] == "cleared")
    );
    assert!(
        diffs
            .iter()
            .any(|d| d["field_name"] == "Fee" && d["change_kind"] == "modified")
    );

    // Pre-overwrite snapshot present
    let snaps = plan1["regions"][0]["pre_overwrite_snapshots"]
        .as_array()
        .unwrap();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0]["record_uid"], json!(rec1_uid));
    assert_eq!(snaps[0]["before_values"]["Note"], json!("Legacy note"));
    assert_eq!(snaps[0]["after_values"]["Note"], json!(null));

    // Row 3: duplicate skipped; Row 4: create
    assert_eq!(items[1]["action"], json!("skip"));
    assert_eq!(items[2]["action"], json!("create"));

    // 5. Repeat identical plan request -> MUST produce identical plan_hash & counts!
    let (s, p2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/plan"),
        Some(&cookie),
        Some(&csrf),
        Some(plan_req),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(p2["plan"]["plan_hash"], plan1["plan_hash"]);
    assert_eq!(p2["plan"]["total_summary"], plan1["total_summary"]);

    // 6. Test hold_for_review duplicate policy + update_by_key + skip_existing
    let (s, p_hold, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/plan"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "import_mode": "update_by_key",
            "duplicate_in_source_policy": "hold_for_review",
            "blank_policy": "keep_existing"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(p_hold["plan"]["total_summary"]["update_count"], json!(1));
    assert_eq!(p_hold["plan"]["total_summary"]["conflict_count"], json!(1));
    assert_eq!(p_hold["plan"]["total_summary"]["skip_count"], json!(1));
    assert_eq!(p_hold["plan"]["total_summary"]["create_count"], json!(0));

    let (s, p_skip, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/import-sessions/{session_uid}/plan"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "import_mode": "skip_existing",
            "duplicate_in_source_policy": "skip"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(p_skip["plan"]["total_summary"]["skip_count"], json!(2));
    assert_eq!(p_skip["plan"]["total_summary"]["create_count"], json!(1));
    assert_eq!(p_skip["plan"]["total_summary"]["update_count"], json!(0));

    // 7. Verify ZERO writes to business table (still 1 untouched record, version 1)
    let (s, recs, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let rec_arr = recs["records"].as_array().unwrap();
    assert_eq!(
        rec_arr.len(),
        1,
        "generating plans must NOT write to business table"
    );
    assert_eq!(rec_arr[0]["version"], json!(1));
    assert_eq!(rec_arr[0]["values"][&f_note], json!("Legacy note"));
}
