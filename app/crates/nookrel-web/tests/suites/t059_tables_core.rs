//! T059 integration tests: structured data tables core (PRD §07 & §13.4).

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
    let tmp = TempDirGuard::new("t059");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t059"), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    (build_router_with_state(state), services, tmp)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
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
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, set_cookie, val)
}

#[tokio::test]
async fn t059_structured_table_schema_sparse_index_projection_cursor_and_duplicate() {
    let (app, services, _tmp) = make_app().await;

    // 1. Setup owner & login
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t059",
            "team_name": "Nookrel T059 Team",
            "admin_username": "owner",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, cookie_opt, login_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "owner", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie_opt.unwrap();
    let csrf = login_body["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create project
    let (st, _, proj_body) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "采购台账项目", "description": "T059 test" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj_body["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. Create structured table with 4 fields (none indexed initially)
    let (st, _, tbl_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "name": "供应商清单",
            "description": "核心供应商台账",
            "fields": [
                { "name": "供应商名称", "field_type": "text", "is_primary": true },
                { "name": "分类", "field_type": "text" },
                { "name": "备注A", "field_type": "text" },
                { "name": "备注B", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl_body["table"]["table_uid"].as_str().unwrap().to_owned();
    assert_eq!(tbl_body["table"]["schema_version"], 1);
    let fields = tbl_body["table"]["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 4);
    let f_name = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_cat = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_note_a = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_note_b = fields[3]["field_uid"].as_str().unwrap().to_owned();

    // 4. Insert 12 sparse records (only f_name on all 12; f_cat on first 4; f_note_a/b empty)
    let mut rec_uids = Vec::new();
    for i in 0..12 {
        let mut vals = serde_json::Map::new();
        vals.insert(f_name.clone(), json!(format!("供应商-{i:02}")));
        if i < 4 {
            vals.insert(f_cat.clone(), json!("硬件"));
        }
        let (st, _, rec_body) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        rec_uids.push(
            rec_body["record"]["record_uid"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }

    // Verify sparse storage stats: 12 record rows (NOT 12*4=48 cell rows), 0 typed index rows
    let (st, _, stats_body) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/stats"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(stats_body["stats"]["record_rows"], 12);
    assert_eq!(stats_body["stats"]["typed_index_rows"], 0);

    // 5. Enable on-demand typed index on f_cat -> only 4 non-empty rows indexed, EXPLAIN uses idx_tbl_typed_text
    let (st, _, upd_field_body) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_cat}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "采购分类", "is_indexed": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd_field_body["field"]["field_uid"], f_cat);
    assert_eq!(upd_field_body["field"]["name"], "采购分类");
    assert_eq!(upd_field_body["schema_version"], 2);

    let (st, _, stats_after) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/stats"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(stats_after["stats"]["typed_index_rows"], 4);

    let plan = services
        .tables
        .explain_typed_index_query(&puid, &tuid, &f_cat, "硬件")
        .await
        .unwrap();
    let plan_joined = plan.join(" | ");
    assert!(
        plan_joined.contains("idx_tbl_typed_text"),
        "expected EXPLAIN QUERY PLAN to use idx_tbl_typed_text, got: {plan_joined}"
    );

    // 6. Reorder fields -> schema_version becomes 3, old records still reference stable field_uid
    let (st, _, reorder_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/reorder"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "field_uids": [f_cat, f_name, f_note_b, f_note_a] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reorder_body["schema_version"], 3);
    assert_eq!(reorder_body["fields"][0]["field_uid"], f_cat);
    assert_eq!(reorder_body["fields"][1]["field_uid"], f_name);

    // 7. Column projection & cursor pagination (limit=5, only f_name requested -> f_cat MUST NOT be returned)
    let mut collected = Vec::new();
    let mut cursor: Option<String> = None;
    let mut page_count = 0;
    loop {
        let url = match &cursor {
            Some(c) => format!(
                "/api/v1/projects/{puid}/tables/{tuid}/records?fields={f_name}&limit=5&cursor={c}"
            ),
            None => {
                format!("/api/v1/projects/{puid}/tables/{tuid}/records?fields={f_name}&limit=5")
            }
        };
        let (st, _, page_body) = send_json(&app, "GET", &url, Some(&cookie), None, None).await;
        assert_eq!(st, StatusCode::OK);
        page_count += 1;
        for rec in page_body["records"].as_array().unwrap() {
            let vals = rec["values"].as_object().unwrap();
            assert!(
                vals.contains_key(&f_name),
                "projected field must be present"
            );
            assert!(
                !vals.contains_key(&f_cat),
                "unprojected field must NOT be transferred"
            );
            collected.push(rec["record_uid"].as_str().unwrap().to_owned());
        }
        if page_body["has_more"].as_bool().unwrap() {
            cursor = page_body["next_cursor"].as_str().map(str::to_owned);
            assert!(cursor.is_some());
        } else {
            assert!(page_body["next_cursor"].is_null());
            break;
        }
    }
    assert_eq!(page_count, 3);
    assert_eq!(collected, rec_uids);

    // 8. Duplicate structure -> fresh UIDs, same 4 fields in reordered order, ZERO records
    let (st, _, dup_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/duplicate-structure"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "供应商清单（结构副本）" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let dup_tuid = dup_body["table"]["table_uid"].as_str().unwrap().to_owned();
    assert_ne!(dup_tuid, tuid);
    assert_eq!(dup_body["table"]["record_count"], 0);
    let dup_fields = dup_body["table"]["fields"].as_array().unwrap();
    assert_eq!(dup_fields.len(), 4);
    assert_eq!(dup_fields[0]["name"], "采购分类");
    assert_ne!(dup_fields[0]["field_uid"], f_cat);

    let (st, _, dup_recs) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{dup_tuid}/records"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(dup_recs["records"].as_array().unwrap().is_empty());

    // 9. Viewer cannot write tables/records
    let (st, _, u_body) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "username": "viewer1",
            "password": "Password123!@#",
            "display_name": "Viewer One"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let viewer_uid = u_body["user_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "subject_uid": viewer_uid, "role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, v_cookie_opt, v_login) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "viewer1", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let v_cookie = v_cookie_opt.unwrap();
    let v_csrf = v_login["csrf_token"].as_str().unwrap().to_owned();

    // Viewer can read
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&v_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Viewer cannot create record
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&v_cookie),
        Some(&v_csrf),
        Some(json!({ "values": {} })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn t059_rename_table_updates_metadata_enforces_validation_cas_leases_and_permissions() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup root_admin & login
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t059",
            "team_name": "Nookrel Rename Team",
            "admin_username": "owner_rename",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, own_c_opt, own_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "owner_rename", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let own_c = own_c_opt.unwrap();
    let own_csrf = own_l["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create project, editor, and viewer
    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "表重命名测试项目" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, ed_u) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "username": "editor_rename",
            "password": "Password123!@#",
            "display_name": "Editor Rename"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let editor_uid = ed_u["user_uid"].as_str().unwrap().to_owned();

    let (st, _, vw_u) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "username": "viewer_rename",
            "password": "Password123!@#",
            "display_name": "Viewer Rename"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let viewer_uid = vw_u["user_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&editor_uid, "editor"), (&viewer_uid, "viewer")] {
        let (st, _, _) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let (_, ed_c_opt, ed_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "editor_rename", "password": "Password123!@#" })),
    )
    .await;
    let ed_c = ed_c_opt.unwrap();
    let ed_csrf = ed_l["csrf_token"].as_str().unwrap().to_owned();

    let (_, vw_c_opt, vw_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "viewer_rename", "password": "Password123!@#" })),
    )
    .await;
    let vw_c = vw_c_opt.unwrap();
    let vw_csrf = vw_l["csrf_token"].as_str().unwrap().to_owned();

    // 3. Create table and 1 record
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "内容排期",
            "description": "初始说明",
            "fields": [{ "name": "名称", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_name = tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, rec) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_name.clone(): "发布公告" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ruid = rec["record"]["record_uid"].as_str().unwrap().to_owned();

    // 4. Rename table (name only) -> schema_version becomes 2, description & records preserved
    let (st, _, renamed1) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "  Q3 内容排期表  ",
            "expected_schema_version": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(renamed1["table"]["table_uid"], tuid);
    assert_eq!(renamed1["table"]["name"], "Q3 内容排期表");
    assert_eq!(renamed1["table"]["description"], "初始说明");
    assert_eq!(renamed1["table"]["schema_version"], 2);
    assert_eq!(renamed1["table"]["record_count"], 1);

    // 5. Rename table + update description -> schema_version becomes 3
    let (st, _, renamed2) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "市场内容总表",
            "description": "统一管理市场排期与素材",
            "expected_schema_version": 2
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(renamed2["table"]["name"], "市场内容总表");
    assert_eq!(renamed2["table"]["description"], "统一管理市场排期与素材");
    assert_eq!(renamed2["table"]["schema_version"], 3);

    // GET /tables and GET /tables/{tuid} and GET /records reflect updated metadata & intact records
    let (st, _, list_body) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list_body["tables"][0]["name"], "市场内容总表");
    assert_eq!(
        list_body["tables"][0]["description"],
        "统一管理市场排期与素材"
    );
    assert_eq!(list_body["tables"][0]["schema_version"], 3);

    let (st, _, recs_body) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(recs_body["records"][0]["record_uid"], ruid);
    assert_eq!(recs_body["records"][0]["values"][&f_name], "发布公告");

    // 6. Validation errors return structured message_id
    let (st, _, empty_err) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "   " })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(empty_err["code"], "VALIDATION_ERROR");
    assert_eq!(empty_err["message_id"], "table.name.invalid");

    let long_name = "表".repeat(121);
    let (st, _, long_err) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": long_name })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(long_err["code"], "VALIDATION_ERROR");
    assert_eq!(long_err["message_id"], "table.name.invalid");

    // 7. Stale expected_schema_version -> 409 SCHEMA_VERSION_CONFLICT
    let (st, _, conflict_err) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "过时版本", "expected_schema_version": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(conflict_err["code"], "SCHEMA_VERSION_CONFLICT");

    // 8. Schema lease exclusivity: editor holds lease -> owner blocked 423; editor with token succeeds
    let (st, _, lease_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease_tok = lease_body["lease"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, locked_err) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "被锁定拦截" })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);
    assert_eq!(locked_err["code"], "ALREADY_LOCKED");

    let (st, _, leased_ok) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "name": "租约持有者重命名",
            "schema_lease_token": lease_tok,
            "expected_schema_version": 3
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(leased_ok["table"]["name"], "租约持有者重命名");
    assert_eq!(leased_ok["table"]["schema_version"], 4);

    // 9. Viewer cannot rename table -> 403 FORBIDDEN
    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&vw_c),
        Some(&vw_csrf),
        Some(json!({ "name": "只读越权改名" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn t059_required_field_error_mapping_column_rename_and_workbook_rename() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup owner & login
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t059",
            "team_name": "Nookrel T059 Validation Team",
            "admin_username": "owner_val",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, own_c_opt, own_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "owner_val", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let own_c = own_c_opt.unwrap();
    let own_csrf = own_l["csrf_token"].as_str().unwrap().to_owned();

    // Create a second editor user to test workbook lease exclusion on rename
    let (st, _, ed_u) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "username": "editor_val",
            "display_name": "Editor Val",
            "password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let editor_uid = ed_u["user_uid"].as_str().unwrap().to_owned();

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "表字段校验与工作簿改名测试" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "subject_uid": editor_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, ed_c_opt, ed_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "editor_val", "password": "Password123!@#" })),
    )
    .await;
    let ed_c = ed_c_opt.unwrap();
    let ed_csrf = ed_l["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create table with required+unique primary column "名称" and status column "状态"
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "文本资产表",
            "fields": [
                { "name": "名称", "field_type": "text", "is_primary": true, "is_required": true, "is_unique": true },
                {
                    "name": "状态",
                    "field_type": "status",
                    "config": {
                        "options": [
                            { "id": "todo", "label": "待开始", "order": 0 },
                            { "id": "done", "label": "已完成", "order": 1 }
                        ]
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_name = tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_status = tbl["table"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. Empty create returns structured message_id "table.field.required" (not "system.error.internal")
    let (st, _, req_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": {} })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(req_err["code"], "VALIDATION_ERROR");
    assert_eq!(req_err["message_id"], "table.field.required");
    assert!(
        req_err["message"]
            .as_str()
            .unwrap_or("")
            .contains(&format!("table.field.required:{f_name}"))
    );

    // 4. Create valid record, then verify unique violation & invalid option return structured message_ids
    let (st, _, created) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_name.clone(): "资产-01", f_status.clone(): "todo" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ruid = created["record"]["record_uid"].as_str().unwrap().to_owned();

    let (st, _, dup_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_name.clone(): "资产-01" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(dup_err["message_id"], "table.field.unique_violation");

    let (st, _, opt_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(
            json!({ "values": { f_name.clone(): "资产-02", f_status.clone(): "nonexistent_opt" } }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(opt_err["message_id"], "table.field.option_not_found");

    // 5. Rename both primary field ("名称" -> "资产名称") and status field ("状态" -> "流转状态")
    let (st, _, ren1) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_name}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "资产名称" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ren1["field"]["name"], "资产名称");

    let (st, _, ren2) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "流转状态" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ren2["field"]["name"], "流转状态");

    // Update row name and verify persisted
    let (st, _, upd_rec) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{ruid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_name.clone(): "资产-01-已修改" } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd_rec["record"]["values"][&f_name], "资产-01-已修改");

    // 6. Workbook rename endpoint: valid rename, invalid empty name, and lease exclusivity
    let (st, _, wb_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "初始工作簿" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wb_body["workbook"]["workbook_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, wb_renamed) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "  Q4 预算工作簿  " })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wb_renamed["workbook"]["name"], "Q4 预算工作簿");

    let (st, _, wb_bad) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "   " })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(wb_bad["message_id"], "table.name.invalid");

    // Editor acquires workbook lease -> Owner blocked 423; Editor can rename
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, wb_locked) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "他人尝试改名" })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);
    assert_eq!(wb_locked["code"], "ALREADY_LOCKED");

    let (st, _, wb_ed_ok) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "name": "租约持有者工作簿" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wb_ed_ok["workbook"]["name"], "租约持有者工作簿");

    // 7. Field deletion protection & clean field/record deletion
    let (st, _, del_primary_err) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_name}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(
        del_primary_err["message_id"],
        "table.field.cannot_delete_primary"
    );

    let (st, _, del_unconfirmed_err) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "confirm": false })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        del_unconfirmed_err["message_id"],
        "table.field.delete_confirmation_required"
    );

    let (st, _, del_field_ok) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_status}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_field_ok["result"]["deleted_field_uid"], f_status);

    let (st, _, tbl_after_del_field) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let remaining_fields = tbl_after_del_field["table"]["fields"].as_array().unwrap();
    assert_eq!(remaining_fields.len(), 1);
    assert_eq!(remaining_fields[0]["field_uid"], f_name);
    assert_eq!(tbl_after_del_field["table"]["record_count"], 1);

    let (st, _, del_rec_ok) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{ruid}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_rec_ok["ok"], json!(true));

    let (st, _, tbl_after_del_rec) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tbl_after_del_rec["table"]["record_count"], 0);
}

#[tokio::test]
async fn t059_delete_table_enforces_rbac_leases_and_recycle_bin_restore() {
    let (app, services, _tmp) = make_app().await;

    // 1. Setup root_admin & login
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t059",
            "team_name": "Nookrel Table Delete Team",
            "admin_username": "owner_del",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, own_c_opt, own_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "owner_del", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let own_c = own_c_opt.unwrap();
    let own_csrf = own_l["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create project, editor, and viewer
    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "数据表删除测试项目" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, ed_u) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "username": "editor_del",
            "password": "Password123!@#",
            "display_name": "Editor Del"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let editor_uid = ed_u["user_uid"].as_str().unwrap().to_owned();

    let (st, _, vw_u) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "username": "viewer_del",
            "password": "Password123!@#",
            "display_name": "Viewer Del"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let viewer_uid = vw_u["user_uid"].as_str().unwrap().to_owned();

    for (uid, role) in [(&editor_uid, "editor"), (&viewer_uid, "viewer")] {
        let (st, _, _) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_uid": uid, "role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let (st, ed_c_opt, ed_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "editor_del", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ed_c = ed_c_opt.unwrap();
    let ed_csrf = ed_l["csrf_token"].as_str().unwrap().to_owned();

    let (st, vw_c_opt, vw_l) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "viewer_del", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let vw_c = vw_c_opt.unwrap();
    let vw_csrf = vw_l["csrf_token"].as_str().unwrap().to_owned();

    // 3. Create table and 1 record
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "待删业务表",
            "description": "验证软删与回收站恢复",
            "fields": [{ "name": "名称", "field_type": "text", "is_primary": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_name = tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, rec) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "values": { f_name.clone(): "核心资产-01" } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ruid = rec["record"]["record_uid"].as_str().unwrap().to_owned();

    // 4. Viewer cannot delete table -> 403 FORBIDDEN
    let (st, _, _) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&vw_c),
        Some(&vw_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 5. Editor holding schema lease blocks owner delete -> 423 LOCKED
    let (st, _, s_lease) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let s_tok = s_lease["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, _, locked_schema) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);
    assert_eq!(locked_schema["code"], "ALREADY_LOCKED");

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease/release"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "lease_token": s_tok })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Editor holding record lease also blocks owner delete -> 423 LOCKED
    let (st, _, r_lease) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{ruid}/lease"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let r_tok = r_lease["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, _, locked_rec) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);
    assert_eq!(locked_rec["code"], "ALREADY_LOCKED");

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{ruid}/lease/release"),
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({ "lease_token": r_tok })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 7. Owner holding own schema & record leases can soft-delete -> 200 OK
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{ruid}/lease"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, del_ok) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_ok["ok"], json!(true));

    // Subsequent GET and repeat DELETE return 404, list excludes table
    let (st, _, _) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, _) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        Some(&own_csrf),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Verify edit_leases cleaned up and audit_logs recorded table.soft_deleted
    let (audit_cnt, lease_cnt): (i64, i64) = services
        .pool
        .read({
            let detail_pat = format!("%table={tuid}%");
            let skey = format!("table_schema:{tuid}");
            let rprefix = format!("table_record:{tuid}:%");
            move |conn| {
                let a: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM audit_logs
                     WHERE action = 'table.soft_deleted'
                       AND outcome = 'allowed'
                       AND detail LIKE ?1",
                    [detail_pat],
                    |r| r.get(0),
                )?;
                let l: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM edit_leases
                     WHERE resource_key = ?1 OR resource_key LIKE ?2",
                    [skey, rprefix],
                    |r| r.get(0),
                )?;
                Ok((a, l))
            }
        })
        .await
        .unwrap();
    assert!(audit_cnt >= 1);
    assert_eq!(lease_cnt, 0);

    // 8. Recycle bin lists soft-deleted table, and restore brings it + records back intact
    let (st, _, bin_body) = send_json(
        &app,
        "GET",
        "/api/v1/recycle-bin?resource_type=table",
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        bin_body["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["resource_type"] == "table" && item["resource_uid"] == tuid)
    );

    let (st, _, restore_body) = send_json(
        &app,
        "POST",
        &format!("/api/v1/recycle-bin/table/{tuid}/restore"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(restore_body["restored"], json!(true));

    let (st, _, restored_tbl) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(restored_tbl["table"]["table_uid"], tuid);
    assert_eq!(restored_tbl["table"]["record_count"], 1);

    let (st, _, restored_recs) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(restored_recs["records"][0]["record_uid"], ruid);
    assert_eq!(
        restored_recs["records"][0]["values"][&f_name],
        "核心资产-01"
    );
}
