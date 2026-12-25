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
