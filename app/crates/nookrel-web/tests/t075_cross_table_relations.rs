//! T075 integration tests: Same-project cross-table relations across all 4 cardinalities
//! (`one_to_one`, `one_to_many`, `many_to_one`, `many_to_many`) in both 1-way and 2-way
//! (bidirectional) modes, atomic 1:N transfer, 1:1 cardinality enforcement, cross-project
//! zero-leak 403 boundary, soft-delete stale link preservation + zero deleted title leak +
//! restore automatic reconnection without duplicates, and viewer RBAC enforcement.

use axum::body::Body;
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
    let tmp = TempDirGuard::new("t075");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t075"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_json_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, String, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b
            .header("x-csrf-token", t)
            .header(header::ORIGIN, "http://localhost")
            .header(header::HOST, "localhost");
    }
    let req = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        b.body(Body::from(v.to_string())).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .next()
        .and_then(|s| s.split(';').next())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, raw, val)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (st, ck, _, val) = send_json_raw(app, method, uri, cookie, csrf, body).await;
    (st, ck, val)
}

async fn login_user(app: &axum::Router, username: &str) -> (String, String) {
    let (st, ck, body) = send_json(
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

async fn create_table(
    app: &axum::Router,
    project_uid: &str,
    name: &str,
    cookie: &str,
    csrf: &str,
) -> (String, String) {
    let (st, _, body) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "name": name,
            "fields": [{ "name": "Name", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create table {name} failed: {body}"
    );
    (
        body["table"]["table_uid"].as_str().unwrap().to_owned(),
        body["table"]["primary_field_uid"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

async fn create_record(
    app: &axum::Router,
    project_uid: &str,
    table_uid: &str,
    primary_field_uid: &str,
    label: &str,
    cookie: &str,
    csrf: &str,
) -> String {
    let (st, _, body) = send_json(
        app,
        "POST",
        &format!("/api/v1/projects/{project_uid}/tables/{table_uid}/records"),
        Some(cookie),
        Some(csrf),
        Some(json!({
            "values": { primary_field_uid: label }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create record {label} failed: {body}"
    );
    body["record"]["record_uid"].as_str().unwrap().to_owned()
}

fn link_uids(val: &Value) -> Vec<String> {
    val["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["target_record_uid"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn t075_all_cardinalities_1way_2way_cross_project_soft_delete_restore_and_rbac() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Bootstrap team owner + create viewer
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t075",
            "team_name": "Nookrel T075 Team",
            "admin_username": "owner_t075",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (owner_ck, owner_csrf) = login_user(&app, "owner_t075").await;

    let (st, _, viewer_user) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "username": "viewer_t075", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create viewer failed: {viewer_user}"
    );
    let viewer_uid = viewer_user["user_uid"].as_str().unwrap().to_owned();
    let (viewer_ck, viewer_csrf) = login_user(&app, "viewer_t075").await;

    // 2. Create Project A and Project B (for cross-project isolation tests)
    let (st, _, p_a) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "Alpha Workspace" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let prj_a = p_a["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, p_b) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "Top Secret Project B" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let prj_b = p_b["project"]["project_uid"].as_str().unwrap().to_owned();

    // Add viewer_t075 as viewer on Project A
    let (st, _, add_mem) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/members"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "subject_kind": "human",
            "subject_uid": viewer_uid,
            "role": "viewer"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "add viewer failed: {add_mem}");

    // 3. Create tables in Project A & Project B
    let (tbl_sup, fld_sup_name) =
        create_table(&app, &prj_a, "Suppliers", &owner_ck, &owner_csrf).await;
    let (tbl_ast, fld_ast_name) =
        create_table(&app, &prj_a, "Assets", &owner_ck, &owner_csrf).await;
    let (tbl_tag, fld_tag_name) = create_table(&app, &prj_a, "Tags", &owner_ck, &owner_csrf).await;
    let (tbl_badge, fld_badge_name) =
        create_table(&app, &prj_a, "Badges", &owner_ck, &owner_csrf).await;
    let (tbl_secret_b, fld_secret_b_name) = create_table(
        &app,
        &prj_b,
        "Classified Nuclear Codes Table",
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // Seed records
    let sup_a = create_record(
        &app,
        &prj_a,
        &tbl_sup,
        &fld_sup_name,
        "Alpha Cloud",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let sup_b = create_record(
        &app,
        &prj_a,
        &tbl_sup,
        &fld_sup_name,
        "Beta Cloud",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let ast_1 = create_record(
        &app,
        &prj_a,
        &tbl_ast,
        &fld_ast_name,
        "Server-01-Confidential",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let ast_2 = create_record(
        &app,
        &prj_a,
        &tbl_ast,
        &fld_ast_name,
        "Server-02",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let tag_1 = create_record(
        &app,
        &prj_a,
        &tbl_tag,
        &fld_tag_name,
        "Production",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let tag_2 = create_record(
        &app,
        &prj_a,
        &tbl_tag,
        &fld_tag_name,
        "Critical",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let badge_1 = create_record(
        &app,
        &prj_a,
        &tbl_badge,
        &fld_badge_name,
        "Gold-Badge-1",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let badge_2 = create_record(
        &app,
        &prj_a,
        &tbl_badge,
        &fld_badge_name,
        "Silver-Badge-2",
        &owner_ck,
        &owner_csrf,
    )
    .await;
    let secret_rec_b = create_record(
        &app,
        &prj_b,
        &tbl_secret_b,
        &fld_secret_b_name,
        "UltraSecretRecordTitle999",
        &owner_ck,
        &owner_csrf,
    )
    .await;

    // =========================================================================
    // 4. Cross-project relation field creation -> 403 & ZERO target metadata leak
    // =========================================================================
    let (st, _, raw, body) = send_json_raw(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_sup}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Illegal Cross Project",
            "target_table_uid": tbl_secret_b,
            "cardinality": "many_to_many",
            "is_bidirectional": true
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "cross-project rel must be 403: {raw}"
    );
    assert_eq!(
        body["message_id"].as_str(),
        Some("table.relation.cross_project_forbidden")
    );
    assert!(
        !raw.contains("Classified Nuclear Codes"),
        "target table name leaked: {raw}"
    );
    assert!(
        !raw.contains("Top Secret Project B"),
        "target project name leaked: {raw}"
    );

    // =========================================================================
    // 5. ALL 4 cardinalities in 1-WAY mode (one_to_one, one_to_many, many_to_one, many_to_many)
    // =========================================================================
    // 5a. 1-way one_to_one (Suppliers -> Badges)
    let (st, _, rel_1to1_1way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_sup}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Primary Badge (1-way)",
            "target_table_uid": tbl_badge,
            "cardinality": "one_to_one",
            "is_bidirectional": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "1-way 1:1 failed: {rel_1to1_1way}");
    assert!(rel_1to1_1way["reverse_field_uid"].is_null());
    let fld_1to1_1way = rel_1to1_1way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Link sup_a -> [badge_1]
    let (st, _, links) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_1to1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_1] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "1-way 1:1 link failed: {links}");
    assert_eq!(link_uids(&links), vec![badge_1.clone()]);
    assert_eq!(links["links"][0]["target_table_uid"], tbl_badge);
    assert_eq!(links["links"][0]["display_label"], "Gold-Badge-1");
    assert_eq!(links["links"][0]["stale"], false);

    // 1:1 violation #1: attempt to link 2 targets to sup_a -> 409
    let (st, _, err_body) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_1to1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_1, badge_2] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "1:1 >1 target must be 409: {err_body}"
    );

    // 1:1 violation #2: sup_b attempts to steal badge_1 already bound to sup_a -> 409
    let (st, _, err_body) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_b}/relations/{fld_1to1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_1] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "1:1 stealing bound target must be 409: {err_body}"
    );

    // Unlink sup_a (omitted body = unlink all), then sup_b CAN bind badge_1
    let (st, _, after_unlink) = send_json(
        &app,
        "DELETE",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_1to1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(link_uids(&after_unlink).is_empty());

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_b}/relations/{fld_1to1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_1] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5b. 1-way one_to_many, many_to_one, many_to_many creation & basic link checks
    let (st, _, rel_1tom_1way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_sup}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Owned Assets (1-way)",
            "target_table_uid": tbl_ast,
            "cardinality": "one_to_many",
            "is_bidirectional": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(rel_1tom_1way["reverse_field_uid"].is_null());
    let fld_1tom_1way = rel_1tom_1way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_1tom_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [ast_1, ast_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, rel_mto1_1way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Fallback Supplier (1-way)",
            "target_table_uid": tbl_sup,
            "cardinality": "many_to_one",
            "is_bidirectional": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(rel_mto1_1way["reverse_field_uid"].is_null());
    let fld_mto1_1way = rel_mto1_1way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // many_to_one rejects 2 targets on source
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_mto1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a, sup_b] })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    // many_to_one allows both ast_1 and ast_2 to link to sup_a
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_mto1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_2}/relations/{fld_mto1_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, rel_mtom_1way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Quick Tags (1-way)",
            "target_table_uid": tbl_tag,
            "cardinality": "many_to_many",
            "is_bidirectional": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(rel_mtom_1way["reverse_field_uid"].is_null());
    let fld_mtom_1way = rel_mtom_1way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_mtom_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [tag_1, tag_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // =========================================================================
    // 6. Cross-project record link -> 403 & ZERO target record title leaked!
    // =========================================================================
    let (st, _, raw, body) = send_json_raw(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_mtom_1way}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [secret_rec_b] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "cross-project record link must be 403: {raw}"
    );
    assert_eq!(
        body["message_id"].as_str(),
        Some("table.relation.cross_project_forbidden")
    );
    assert!(
        !raw.contains("UltraSecretRecordTitle999"),
        "target record title leaked: {raw}"
    );

    // =========================================================================
    // 7. ALL 4 cardinalities in 2-WAY (BIDIRECTIONAL) mode
    // =========================================================================

    // 7a. 2-way one_to_one (Suppliers <-> Badges)
    let (st, _, rel_1to1_2way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_sup}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Exclusive Badge",
            "target_table_uid": tbl_badge,
            "cardinality": "one_to_one",
            "is_bidirectional": true,
            "reverse_field_name": "Badge Owner"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let fld_sup_badge = rel_1to1_2way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let fld_badge_sup = rel_1to1_2way["reverse_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Link sup_a -> badge_1 -> verify reverse badge_1 -> sup_a
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_badge}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_1] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, rev_links) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_badge}/records/{badge_1}/relations/{fld_badge_sup}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(link_uids(&rev_links), vec![sup_a.clone()]);

    // Replace sup_a -> badge_2 -> verify badge_1 cleared & badge_2 -> sup_a
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_badge}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, _, rev_b1) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_badge}/records/{badge_1}/relations/{fld_badge_sup}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    let (_, _, rev_b2) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_badge}/records/{badge_2}/relations/{fld_badge_sup}"),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert!(link_uids(&rev_b1).is_empty());
    assert_eq!(link_uids(&rev_b2), vec![sup_a.clone()]);

    // Attempt sup_b stealing badge_2 on 2-way 1:1 -> rejected 409!
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_b}/relations/{fld_sup_badge}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [badge_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // 7b. 2-way one_to_many (Suppliers -> Assets, inverse Assets -> Supplier many_to_one)
    let (st, _, rel_1tom_2way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_sup}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Assets",
            "target_table_uid": tbl_ast,
            "cardinality": "one_to_many",
            "is_bidirectional": true,
            "reverse_field_name": "Supplier"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let fld_sup_assets = rel_1tom_2way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let fld_ast_supplier = rel_1tom_2way["reverse_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Link sup_a -> [ast_1, ast_2]
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [ast_1, ast_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Verify reverse links on ast_1 and ast_2
    let (_, _, rev_a1) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(link_uids(&rev_a1), vec![sup_a.clone()]);

    // ATOMIC 1:N TRANSFER: Move ast_1 from sup_a to sup_b via sup_b PUT!
    let (st, _, sup_b_links) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_b}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [ast_1] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "1:N transfer failed: {sup_b_links}");
    assert_eq!(link_uids(&sup_b_links), vec![ast_1.clone()]);

    // Verify BOTH sup_a (now only [ast_2]) and ast_1 reverse (now [sup_b]) updated atomically!
    let (_, _, sup_a_links) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(link_uids(&sup_a_links), vec![ast_2.clone()]);

    let (_, _, ast_1_rev) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(link_uids(&ast_1_rev), vec![sup_b.clone()]);

    // Also test transferring back via the child's many_to_one reverse field!
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, _, sup_b_after_back) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_b}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    let (_, _, sup_a_after_back) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert!(link_uids(&sup_b_after_back).is_empty());
    let mut got_a = link_uids(&sup_a_after_back);
    got_a.sort();
    let mut exp_a = vec![ast_1.clone(), ast_2.clone()];
    exp_a.sort();
    assert_eq!(got_a, exp_a);

    // 7c. 2-way many_to_one (Badges -> Suppliers, inverse Suppliers -> Badges one_to_many)
    let (st, _, rel_mto1_2way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_badge}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Issuer Supplier",
            "target_table_uid": tbl_sup,
            "cardinality": "many_to_one",
            "is_bidirectional": true,
            "reverse_field_name": "Issued Badges"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let fld_badge_issuer = rel_mto1_2way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let fld_sup_issued = rel_mto1_2way["reverse_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_badge}/records/{badge_1}/relations/{fld_badge_issuer}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_badge}/records/{badge_2}/relations/{fld_badge_issuer}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [sup_a] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, _, issued_links) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_issued}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(issued_links["links"].as_array().unwrap().len(), 2);

    // 7d. 2-way many_to_many (Assets <-> Tags) + partial & full unlink consistency
    let (st, _, rel_mtom_2way) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/relations"),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({
            "name": "Tags",
            "target_table_uid": tbl_tag,
            "cardinality": "many_to_many",
            "is_bidirectional": true,
            "reverse_field_name": "Tagged Assets"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let fld_ast_tags = rel_mtom_2way["source_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let fld_tag_assets = rel_mtom_2way["reverse_field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_tags}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [tag_1, tag_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_2}/relations/{fld_ast_tags}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [tag_1, tag_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Partial unlink: remove tag_1 from ast_1 -> tag_1 reverse now only has [ast_2], tag_2 still has [ast_1, ast_2]
    let (st, _, rem) = send_json(
        &app,
        "DELETE",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_tags}"
        ),
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "target_record_uids": [tag_1] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(link_uids(&rem), vec![tag_2.clone()]);

    let (_, _, tag_1_rev) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_tag}/records/{tag_1}/relations/{fld_tag_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(link_uids(&tag_1_rev), vec![ast_2.clone()]);

    let (_, _, tag_2_rev) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_tag}/records/{tag_2}/relations/{fld_tag_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(tag_2_rev["links"].as_array().unwrap().len(), 2);

    // =========================================================================
    // 8. Soft-delete target record -> source preserved, link stale=true & display_label=null
    //    (ZERO deleted title leak!) -> Restore -> auto-reconnect with ZERO duplicates!
    // =========================================================================
    let (st, _, _) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}"),
        Some(&owner_ck),
        Some(&owner_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Check sup_a's links to Assets: source record sup_a preserved, ast_1 link preserved as stale=true with display_label=null!
    let (st, _, raw_after_del, links_after_del) = send_json_raw(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !raw_after_del.contains("Server-01-Confidential"),
        "deleted target title leaked in relation links: {raw_after_del}"
    );
    let arr = links_after_del["links"].as_array().unwrap();
    assert_eq!(
        arr.len(),
        2,
        "source link row must be preserved on soft-delete"
    );
    let ast1_link = arr
        .iter()
        .find(|l| l["target_record_uid"].as_str() == Some(ast_1.as_str()))
        .expect("ast_1 stale link preserved");
    assert_eq!(ast1_link["stale"], true);
    assert!(ast1_link["display_label"].is_null());
    let ast2_link = arr
        .iter()
        .find(|l| l["target_record_uid"].as_str() == Some(ast_2.as_str()))
        .expect("ast_2 active link preserved");
    assert_eq!(ast2_link["stale"], false);
    assert_eq!(ast2_link["display_label"], "Server-02");

    // Viewer RBAC check BEFORE restoring: viewer CANNOT restore, create relation, link, or unlink (all 403),
    // but viewer CAN read links (200)!
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&viewer_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "viewer should be allowed to GET links");

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_sup}/relations"),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        Some(json!({
            "name": "Viewer Forbidden",
            "target_table_uid": tbl_ast,
            "cardinality": "many_to_many"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "viewer must not create relation");

    let (st, _, _) = send_json(
        &app,
        "PUT",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        Some(json!({ "target_record_uids": [ast_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "viewer must not link records");

    let (st, _, _) = send_json(
        &app,
        "DELETE",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        Some(json!({ "target_record_uids": [ast_2] })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "viewer must not unlink records");

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/restore"),
        Some(&viewer_ck),
        Some(&viewer_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "viewer must not restore records");

    // Restore ast_1 as owner -> automatically reconnects by original stable target_record_uid with ZERO duplicates!
    let (st, _, restored) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/restore"),
        Some(&owner_ck),
        Some(&owner_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "restore failed: {restored}");
    assert_eq!(restored["record"]["record_uid"], ast_1);

    // Calling restore a second time must be idempotent with ZERO duplicate links!
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/restore"),
        Some(&owner_ck),
        Some(&owner_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, links_after_restore) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_sup}/records/{sup_a}/relations/{fld_sup_assets}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let arr_restored = links_after_restore["links"].as_array().unwrap();
    assert_eq!(
        arr_restored.len(),
        2,
        "must have zero duplicate links after restore: {links_after_restore}"
    );
    let ast1_reconnected = arr_restored
        .iter()
        .find(|l| l["target_record_uid"].as_str() == Some(ast_1.as_str()))
        .expect("ast_1 reconnected");
    assert_eq!(ast1_reconnected["stale"], false);
    assert_eq!(ast1_reconnected["display_label"], "Server-01-Confidential");

    // Reverse side on ast_1 is also reconnected with zero duplicates!
    let (st, _, rev_after_restore) = send_json(
        &app,
        "GET",
        &format!(
            "/api/v1/projects/{prj_a}/tables/{tbl_ast}/records/{ast_1}/relations/{fld_ast_supplier}"
        ),
        Some(&owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rev_arr = rev_after_restore["links"].as_array().unwrap();
    assert_eq!(rev_arr.len(), 1);
    assert_eq!(rev_arr[0]["target_record_uid"], sup_a);
    assert_eq!(rev_arr[0]["stale"], false);
    assert_eq!(rev_arr[0]["display_label"], "Alpha Cloud");
}
