//! T060 integration tests: whole-table schema edit lease, record-level write lease,
//! concurrent single-row CAS conflict, and schema-version batch conflict rollback.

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
    let tmp = TempDirGuard::new("t060");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t060"), false, None, None)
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
async fn t060_schema_lease_record_lease_concurrent_row_and_batch_schema_conflict() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup owner + create memberA & memberB
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t060",
            "team_name": "Nookrel T060 Team",
            "admin_username": "owner",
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
        Some(json!({ "identifier": "owner", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let own_c = own_c_opt.unwrap();
    let own_csrf = own_l["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, ua) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(
            json!({ "username": "mema", "password": "Password123!@#", "display_name": "Member A" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let uid_a = ua["user_uid"].as_str().unwrap().to_owned();

    let (st, _, ub) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(
            json!({ "username": "memb", "password": "Password123!@#", "display_name": "Member B" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let uid_b = ub["user_uid"].as_str().unwrap().to_owned();

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "并发冲突测试项目" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    for uid in [&uid_a, &uid_b] {
        let (st, _, _) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/members"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "subject_uid": uid, "role": "editor" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let (_, ca_opt, la) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "mema", "password": "Password123!@#" })),
    )
    .await;
    let ca = ca_opt.unwrap();
    let csrf_a = la["csrf_token"].as_str().unwrap().to_owned();

    let (_, cb_opt, lb) = send_json(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "memb", "password": "Password123!@#" })),
    )
    .await;
    let cb = cb_opt.unwrap();
    let csrf_b = lb["csrf_token"].as_str().unwrap().to_owned();

    // 2. Create table + 3 records (rec1, rec2, rec3)
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "工单表",
            "fields": [
                { "name": "标题", "field_type": "text", "is_primary": true },
                { "name": "状态", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let f_title = tbl["table"]["fields"][0]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let f_status = tbl["table"]["fields"][1]["field_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut recs = Vec::new();
    for label in ["行1-原始", "行2-原始", "行3-未涉及"] {
        let mut vals = serde_json::Map::new();
        vals.insert(f_title.clone(), json!(label));
        vals.insert(f_status.clone(), json!("待处理"));
        let (st, _, r) = send_json(
            &app,
            "POST",
            &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({ "values": vals })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        recs.push(r["record"]["record_uid"].as_str().unwrap().to_owned());
    }
    let (rec1, rec2, rec3) = (&recs[0], &recs[1], &recs[2]);

    // 3. Whole-table schema lease exclusivity + admin takeover with reason
    let (st, _, sl_a) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease"),
        Some(&ca),
        Some(&csrf_a),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let schema_tok_a = sl_a["lease"]["lease_token"].as_str().unwrap().to_owned();

    // Member B cannot acquire or add field without the schema lease
    let (st, _, lock_b) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease"),
        Some(&cb),
        Some(&csrf_b),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);
    assert_eq!(lock_b["holder_uid"], uid_a);

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&cb),
        Some(&csrf_b),
        Some(json!({ "name": "非法新增列", "field_type": "text" })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);

    // Owner takeover requires non-empty reason; non-admin member B cannot takeover
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease/takeover"),
        Some(&cb),
        Some(&csrf_b),
        Some(json!({ "reason": "尝试越权接管" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease/takeover"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "reason": "   " })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, to_res) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease/takeover"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "reason": "紧急结构调整接管" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(to_res["previous_holder_uid"], uid_a);
    assert!(to_res["notification_event_uid"].as_str().is_some());
    let schema_tok_own = to_res["lease"]["lease_token"].as_str().unwrap().to_owned();

    // Member A's displaced token is rejected
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&ca),
        Some(&csrf_a),
        Some(json!({ "name": "过期租约列", "field_type": "text", "schema_lease_token": schema_tok_a })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);

    // Owner releases schema lease so future schema checks are clean
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/schema-lease/release"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "lease_token": schema_tok_own })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 4. Record-level lease on rec1: blocks Member B on rec1, allows Member B on rec2
    let (st, _, rl_a) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1}/lease"),
        Some(&ca),
        Some(&csrf_a),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rec_tok_a = rl_a["lease"]["lease_token"].as_str().unwrap().to_owned();

    let (st, _, _) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1}"),
        Some(&cb),
        Some(&csrf_b),
        Some(json!({ "values": { f_status.clone(): "被抢写" }, "expected_version": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);

    let (st, _, r2_ok) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec2}"),
        Some(&cb),
        Some(&csrf_b),
        Some(json!({ "values": { f_status.clone(): "独立行成功" }, "expected_version": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r2_ok["record"]["version"], 2);

    // Release rec1 lease
    let (st, _, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1}/lease/release"),
        Some(&ca),
        Some(&csrf_a),
        Some(json!({ "lease_token": rec_tok_a })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5. Concurrent modifications to SAME row (rec1 v1): strictly ONE succeeds (200), ONE conflicts (409)
    let rec1_url = format!("/api/v1/projects/{puid}/tables/{tuid}/records/{rec1}");
    let f1 = send_json(
        &app,
        "PATCH",
        &rec1_url,
        Some(&ca),
        Some(&csrf_a),
        Some(json!({ "values": { f_status.clone(): "并发A" }, "expected_version": 1 })),
    );
    let f2 = send_json(
        &app,
        "PATCH",
        &rec1_url,
        Some(&cb),
        Some(&csrf_b),
        Some(json!({ "values": { f_status.clone(): "并发B" }, "expected_version": 1 })),
    );
    let ((s1, _, _), (s2, _, _)) = tokio::join!(f1, f2);
    let statuses = [s1, s2];
    assert_eq!(
        statuses.iter().filter(|&&s| s == StatusCode::OK).count(),
        1,
        "exactly one concurrent write on rec1 must succeed: {statuses:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|&&s| s == StatusCode::CONFLICT)
            .count(),
        1,
        "exactly one concurrent write on rec1 must return 409 CONFLICT: {statuses:?}"
    );

    // 6. Schema change invalidates stale-schema batch & atomic item conflict leaves uninvolved records intact
    // Add field -> schema_version becomes 2
    let (st, _, add_f) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "新增字段", "field_type": "text" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(add_f["schema_version"], 2);

    // Batch using stale expected_schema_version = 1 MUST be rejected cleanly
    let (st, _, batch_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/batch"),
        Some(&ca),
        Some(&csrf_a),
        Some(json!({
            "expected_schema_version": 1,
            "items": [
                { "op": "update", "record_uid": rec1, "expected_version": 2, "values": { f_status.clone(): "旧结构应被拒" } },
                { "op": "create", "values": { f_title.clone(): "不应创建" } }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(batch_err["code"], "SCHEMA_VERSION_CONFLICT");

    // Atomic batch rollback on item conflict (valid rec2 v2 + stale rec1 v1)
    let (st, _, item_err) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records/batch"),
        Some(&ca),
        Some(&csrf_a),
        Some(json!({
            "expected_schema_version": 2,
            "items": [
                { "op": "update", "record_uid": rec2, "expected_version": 2, "values": { f_status.clone(): "事务回滚测试" } },
                { "op": "update", "record_uid": rec1, "expected_version": 1, "values": { f_status.clone(): "旧版本冲突" } }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(item_err["code"], "RECORD_VERSION_CONFLICT");

    // Verify rec2 still v2 "独立行成功" and uninvolved rec3 still v1 "行3-未涉及"
    let (st, _, page) = send_json(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(&own_c),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rows = page["records"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let r2_row = rows.iter().find(|r| r["record_uid"] == *rec2).unwrap();
    assert_eq!(r2_row["version"], 2);
    assert_eq!(r2_row["values"][&f_status], "独立行成功");
    let r3_row = rows.iter().find(|r| r["record_uid"] == *rec3).unwrap();
    assert_eq!(r3_row["version"], 1);
    assert_eq!(r3_row["values"][&f_title], "行3-未涉及");
    assert_eq!(r3_row["values"][&f_status], "待处理");
}
