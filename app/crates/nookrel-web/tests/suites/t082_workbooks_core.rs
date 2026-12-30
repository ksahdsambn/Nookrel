//! T082 integration tests: Workbook CRUD, 64x16 sparse chunk snapshots, op log,
//! single-workbook edit lease exclusivity & takeover, native Rust calculation parity,
//! close/reopen persistence, version restore (remains editable), and RBAC isolation.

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

async fn make_app() -> (axum::Router, Arc<AppServices>, TempDirGuard) {
    let tmp = TempDirGuard::new("t082");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t082"),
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

async fn req_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Vec<String>, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    b = b.header("origin", "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let body_bytes = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        Body::from(v.to_string())
    } else {
        Body::empty()
    };
    let resp = app
        .clone()
        .oneshot(b.body(body_bytes).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let set_cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let raw = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&raw).unwrap_or_else(|_| json!({}));
    (status, set_cookies, val)
}

fn cookie_header(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .filter_map(|sc| sc.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

#[tokio::test]
async fn t082_workbook_chunks_lease_calc_and_restore() {
    let (app, _svc, _tmp) = make_app().await;

    // 1. Setup & login admin
    let (st, _, val) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t082",
            "team_name": "Nookrel WB",
            "admin_username": "wbadmin",
            "admin_password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {val}");
    let (st, cookies, val) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "wbadmin",
            "password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login: {val}");
    let admin_cookie = cookie_header(&cookies);
    let admin_csrf = val["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create project
    let (st, _, pval) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "WB Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create project: {pval}");
    let project_uid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    // 3. Create workbook (1900 date system)
    let (st, _, wb_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "Budget 2026", "date_system": "1900" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create workbook: {wb_res}");
    let wb_uid = wb_res["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sheet_uid = wb_res["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(wb_res["workbook"]["current_version"], 1);
    assert_eq!(wb_res["workbook"]["non_empty_cells"], 0);

    // 4. Patch without lease MUST be rejected with 423 LOCKED
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "expected_version": 1,
            "patches": [{ "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "10" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);

    // 5. Acquire single-workbook edit lease
    let (st, _, lease_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "acquire lease: {lease_res}");
    let lease_token = lease_res["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    // 6. Write cells across TWO distinct 64x16 chunks:
    //    chunk (0,0): A1=10, B1=20.5, C1="=A1+B1*2", D1="=10/0", E1="=IFERROR(D1,99)", F1="=DATE(2026,12,15)"
    //    chunk (1,1): row=70, col=20 -> 500
    let (st, _, p1) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "expected_version": 1,
            "lease_token": lease_token,
            "label": "baseline_v2",
            "patches": [
                { "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "10" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 1, "input": "20.5" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 2, "input": "=A1+B1*2" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 3, "input": "=10/0" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 4, "input": "=IFERROR(D1,99)" },
                { "sheet_uid": sheet_uid, "row": 0, "col": 5, "input": "=DATE(2026,12,15)" },
                { "sheet_uid": sheet_uid, "row": 70, "col": 20, "input": "500" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch 1: {p1}");
    assert_eq!(p1["result"]["version"], 2);
    assert_eq!(p1["result"]["active_chunk_pointers"], 2);
    assert_eq!(p1["result"]["total_chunk_rows"], 2);
    assert_eq!(
        p1["result"]["updated_cells"][2]["cell"]["value"]["value"],
        51.0
    );
    assert_eq!(
        p1["result"]["updated_cells"][3]["cell"]["value"]["value"],
        "#DIV/0!"
    );
    assert_eq!(
        p1["result"]["updated_cells"][4]["cell"]["value"]["value"],
        99.0
    );
    assert_eq!(
        p1["result"]["updated_cells"][5]["cell"]["value"]["value"],
        46371.0
    );

    // 7. Edit ONLY a single cell in chunk (0,0): A1 -> 100.
    //    Verify ONLY chunk (0,0) is rewritten (updated_chunks.len() == 1, total_chunk_rows == 3, NOT 4!).
    let (st, _, p2) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "expected_version": 2,
            "lease_token": lease_token,
            "patches": [
                { "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "100" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch 2: {p2}");
    assert_eq!(p2["result"]["version"], 3);
    assert_eq!(p2["result"]["updated_chunks"].as_array().unwrap().len(), 1);
    assert_eq!(p2["result"]["total_chunk_rows"], 3);

    // 8. Re-open workbook & chunks: C1 must now be 100 + 20.5*2 = 141, untouched chunk (1,1) still 500
    let (st, _, ch_res) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/chunks?sheet_uid={sheet_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let chunks = ch_res["chunks"].as_array().unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0]["cells"]["0,2"]["value"]["value"], 141.0);
    assert_eq!(chunks[1]["cells"]["70,20"]["value"]["value"], 500.0);

    // 9. Restore version 2 -> creates version 4 with C1=51.0 AND remains editable!
    let (st, _, r_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/versions/2/restore"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "lease_token": lease_token })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "restore v2: {r_res}");
    assert_eq!(r_res["workbook"]["current_version"], 4);

    let (st, _, ch_after_restore) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/chunks?sheet_uid={sheet_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        ch_after_restore["chunks"][0]["cells"]["0,2"]["value"]["value"],
        51.0
    );

    // Edit again after restore (v4 -> v5) to prove restored workbook is editable
    let (st, _, p3) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "expected_version": 4,
            "lease_token": lease_token,
            "patches": [{ "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "25" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch after restore: {p3}");
    assert_eq!(p3["result"]["version"], 5);

    // 10. Release lease
    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "lease_token": lease_token })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn t082_delete_workbook_enforces_rbac_leases_and_recycle_bin_restore() {
    let (app, svc, _tmp) = make_app().await;

    // 1. Setup & login admin
    let (st, _, val) = req_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t082",
            "team_name": "Nookrel WB Delete",
            "admin_username": "wbadmin_del",
            "admin_password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup: {val}");

    let (st, cookies, val) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "wbadmin_del",
            "password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "login: {val}");
    let admin_cookie = cookie_header(&cookies);
    let admin_csrf = val["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create project, editor, and viewer
    let (st, _, pval) = req_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "WB Delete Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create project: {pval}");
    let project_uid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, ed_u) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "username": "wb_editor_del",
            "display_name": "WB Editor Del",
            "password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create editor: {ed_u}");
    let editor_uid = ed_u["user_uid"].as_str().unwrap().to_owned();

    let (st, _, vw_u) = req_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "username": "wb_viewer_del",
            "display_name": "WB Viewer Del",
            "password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create viewer: {vw_u}");
    let viewer_uid = vw_u["user_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&editor_uid, "editor"), (&viewer_uid, "viewer")] {
        let (st, _, mval) = req_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{project_uid}/members"),
            Some(&admin_cookie),
            Some(&admin_csrf),
            Some(json!({ "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "add member {role}: {mval}");
    }

    let (st, ed_cookies, ed_val) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "wb_editor_del",
            "password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let editor_cookie = cookie_header(&ed_cookies);
    let editor_csrf = ed_val["csrf_token"].as_str().unwrap().to_owned();

    let (st, vw_cookies, vw_val) = req_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({
            "identifier": "wb_viewer_del",
            "password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let viewer_cookie = cookie_header(&vw_cookies);
    let viewer_csrf = vw_val["csrf_token"].as_str().unwrap().to_owned();

    // 3. Create workbook and seed one cell to verify data survives soft-delete + restore
    let (st, _, wb_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "name": "Q4 Plan", "date_system": "1900" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create workbook: {wb_res}");
    let wb_uid = wb_res["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let sheet_uid = wb_res["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, own_lease) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let own_tok = own_lease["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/cells"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "expected_version": 1,
            "lease_token": own_tok,
            "patches": [{ "sheet_uid": sheet_uid, "row": 0, "col": 0, "input": "42" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "lease_token": own_tok })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 4. Viewer cannot delete workbook -> 403 FORBIDDEN
    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&viewer_cookie),
        Some(&viewer_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 5. Editor holding workbook lease blocks owner delete -> 423 LOCKED
    let (st, _, ed_lease) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&editor_cookie),
        Some(&editor_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ed_tok = ed_lease["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, locked_res) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);
    assert_eq!(locked_res["code"], "ALREADY_LOCKED");

    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&editor_cookie),
        Some(&editor_csrf),
        Some(json!({ "lease_token": ed_tok })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Owner holding own workbook lease can soft-delete -> 200 OK
    let (st, _, _) = req_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/lease"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, del_res) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete workbook: {del_res}");
    assert_eq!(del_res["ok"], json!(true));
    assert_eq!(del_res["deleted"], json!(true));

    // Subsequent GET returns 404, GET list excludes it, repeat DELETE returns 404
    let (st, _, _) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, list_after_del) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !list_after_del["workbooks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["workbook_uid"] == wb_uid)
    );

    let (st, _, _) = req_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Verify edit_leases cleaned up and audit_logs recorded workbook.soft_deleted
    let (audit_cnt, lease_cnt): (i64, i64) = svc
        .pool
        .read({
            let detail_pat = format!("%workbook={wb_uid}%");
            let res_key = format!("workbook:{wb_uid}");
            move |conn| {
                let a: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM audit_logs
                     WHERE action = 'workbook.soft_deleted'
                       AND outcome = 'allowed'
                       AND detail LIKE ?1",
                    [detail_pat],
                    |r| r.get(0),
                )?;
                let l: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM edit_leases WHERE resource_key = ?1",
                    [res_key],
                    |r| r.get(0),
                )?;
                Ok((a, l))
            }
        })
        .await
        .unwrap();
    assert!(audit_cnt >= 1);
    assert_eq!(lease_cnt, 0);

    // 7. Recycle bin lists soft-deleted workbook, and restore recovers workbook + cell data
    let (st, _, bin_res) = req_json(
        &app,
        "GET",
        "/api/v1/recycle-bin?resource_type=workbook",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        bin_res["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["resource_type"] == "workbook" && item["resource_uid"] == wb_uid)
    );

    let (st, _, restore_res) = req_json(
        &app,
        "POST",
        &format!("/api/v1/recycle-bin/workbook/{wb_uid}/restore"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "restore workbook: {restore_res}");
    assert_eq!(restore_res["restored"], json!(true));

    let (st, _, restored_wb) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(restored_wb["workbook"]["workbook_uid"], wb_uid);
    assert_eq!(restored_wb["workbook"]["non_empty_cells"], 1);

    let (st, _, restored_chunks) = req_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{project_uid}/workbooks/{wb_uid}/chunks?sheet_uid={sheet_uid}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        restored_chunks["chunks"][0]["cells"]["0,0"]["value"]["value"],
        42.0
    );
}
