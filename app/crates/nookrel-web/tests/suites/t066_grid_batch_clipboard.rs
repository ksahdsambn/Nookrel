//! T066 integration tests: grid batch clipboard paste/fill atomic validation,
//! partial merge + explicit `null` clear, rollback with zero writes on every
//! T061–T064 violation, and Undo / Redo batch round-trips with version CAS.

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
    let tmp = TempDirGuard::new("t066");
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let services = Arc::new(
        AppServices::new(pool, &tmp.0, Some("init-tok-t066"), false, None, None)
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

async fn fetch_records(app: &axum::Router, puid: &str, tuid: &str, cookie: &str) -> Vec<Value> {
    let (st, _, page) = send_json(
        app,
        "GET",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/records"),
        Some(cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "list records failed: {page}");
    page["records"].as_array().unwrap().clone()
}

fn find_record<'a>(rows: &'a [Value], rec_uid: &str) -> &'a Value {
    rows.iter()
        .find(|r| r["record_uid"] == rec_uid)
        .expect("record must exist")
}

#[tokio::test]
async fn t066_grid_batch_partial_merge_atomic_validation_and_undo_redo() {
    let (app, _services, _tmp) = make_app().await;

    // 1. Setup team owner + editor user + project
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t066",
            "team_name": "Nookrel T066 Team",
            "admin_username": "owner66",
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (own_c, own_csrf) = login_user(&app, "owner66").await;

    let (st, _, ed_user) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "username": "editor66", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create editor failed: {ed_user}");
    let ed_uid = ed_user["user_uid"].as_str().unwrap().to_owned();

    let (st, _, proj) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "name": "T066 Grid Batch Clipboard Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = proj["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, _, mem_resp) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/members"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({ "subject_kind": "human", "subject_uid": ed_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "add editor failed: {mem_resp}");

    let (ed_c, ed_csrf) = login_user(&app, "editor66").await;

    // 2. Create table covering required, unique, integer, nullable text,
    //    auto_number, created_at, and sensitive columns
    let (st, _, tbl) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/tables"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "name": "库存台账",
            "fields": [
                { "name": "名称", "field_type": "text", "is_primary": true, "is_required": true },
                { "name": "SKU", "field_type": "text", "is_unique": true },
                { "name": "数量", "field_type": "integer" },
                { "name": "备注", "field_type": "text" },
                { "name": "编号", "field_type": "auto_number" },
                { "name": "创建时间", "field_type": "created_at" },
                { "name": "底价", "field_type": "text" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create table failed: {tbl}");
    let tuid = tbl["table"]["table_uid"].as_str().unwrap().to_owned();
    let fields = tbl["table"]["fields"].as_array().unwrap();
    let f_title = fields[0]["field_uid"].as_str().unwrap().to_owned();
    let f_sku = fields[1]["field_uid"].as_str().unwrap().to_owned();
    let f_qty = fields[2]["field_uid"].as_str().unwrap().to_owned();
    let f_notes = fields[3]["field_uid"].as_str().unwrap().to_owned();
    let f_seq = fields[4]["field_uid"].as_str().unwrap().to_owned();
    let f_created = fields[5]["field_uid"].as_str().unwrap().to_owned();
    let f_secret = fields[6]["field_uid"].as_str().unwrap().to_owned();

    // Configure sensitive policy on f_secret (owner can view/edit; editor cannot)
    let (st, _, pol_resp) = send_json(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/tables/{tuid}/fields/{f_secret}"),
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "config": {
                "sensitive_policy": {
                    "enabled": true,
                    "classification": "confidential",
                    "allow_view_roles": ["team_owner"],
                    "allow_edit_roles": ["team_owner"],
                    "allow_export_roles": ["team_owner"],
                    "allow_outbound": false,
                    "allow_model": false,
                    "allow_agent": false
                }
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "configure sensitive policy failed: {pol_resp}"
    );
    let schema_ver = pol_resp["schema_version"].as_i64().unwrap();

    // 3. Seed 3 baseline records
    let create_url = format!("/api/v1/projects/{puid}/tables/{tuid}/records");
    let batch_url = format!("/api/v1/projects/{puid}/tables/{tuid}/records/batch");

    let mut rec_uids = Vec::new();
    let seeds = [
        ("Item A", "SKU-001", 10, "keep-note-a", "COST-100"),
        ("Item B", "SKU-002", 20, "keep-note-b", "COST-200"),
        ("Item C", "SKU-003", 30, "keep-note-c", "COST-300"),
    ];
    for (title, sku, qty, notes, secret) in seeds {
        let (st, _, r) = send_json(
            &app,
            "POST",
            &create_url,
            Some(&own_c),
            Some(&own_csrf),
            Some(json!({
                "values": {
                    f_title.clone(): title,
                    f_sku.clone(): sku,
                    f_qty.clone(): qty,
                    f_notes.clone(): notes,
                    f_secret.clone(): secret
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "seed record failed: {r}");
        rec_uids.push(r["record"]["record_uid"].as_str().unwrap().to_owned());
    }
    let (rec1, rec2, rec3) = (&rec_uids[0], &rec_uids[1], &rec_uids[2]);

    // Helper asserting baseline state is 100% untouched (ZERO writes)
    let assert_baseline_unchanged = |rows: &[Value], context: &str| {
        assert_eq!(rows.len(), 3, "{context}: record count must stay 3");
        let r1 = find_record(rows, rec1);
        assert_eq!(r1["version"], json!(1), "{context}: rec1 version");
        assert_eq!(
            r1["values"][&f_title],
            json!("Item A"),
            "{context}: rec1 title"
        );
        assert_eq!(
            r1["values"][&f_sku],
            json!("SKU-001"),
            "{context}: rec1 sku"
        );
        assert_eq!(r1["values"][&f_qty], json!(10), "{context}: rec1 qty");
        assert_eq!(
            r1["values"][&f_notes],
            json!("keep-note-a"),
            "{context}: rec1 notes"
        );
        assert_eq!(
            r1["values"][&f_seq],
            json!(1),
            "{context}: rec1 auto_number"
        );
        assert_eq!(
            r1["values"][&f_secret],
            json!("COST-100"),
            "{context}: rec1 secret"
        );

        let r2 = find_record(rows, rec2);
        assert_eq!(r2["version"], json!(1), "{context}: rec2 version");
        assert_eq!(
            r2["values"][&f_title],
            json!("Item B"),
            "{context}: rec2 title"
        );
        assert_eq!(
            r2["values"][&f_sku],
            json!("SKU-002"),
            "{context}: rec2 sku"
        );
        assert_eq!(r2["values"][&f_qty], json!(20), "{context}: rec2 qty");
        assert_eq!(
            r2["values"][&f_notes],
            json!("keep-note-b"),
            "{context}: rec2 notes"
        );
        assert_eq!(
            r2["values"][&f_seq],
            json!(2),
            "{context}: rec2 auto_number"
        );
        assert_eq!(
            r2["values"][&f_secret],
            json!("COST-200"),
            "{context}: rec2 secret"
        );

        let r3 = find_record(rows, rec3);
        assert_eq!(r3["version"], json!(1), "{context}: rec3 version");
        assert_eq!(
            r3["values"][&f_sku],
            json!("SKU-003"),
            "{context}: rec3 sku"
        );
        assert_eq!(r3["values"][&f_qty], json!(30), "{context}: rec3 qty");
    };

    // 4. Duplicate unique value against existing row (rec1 valid, rec2 collides with rec3) -> 409 + ZERO writes
    let (st, _, err_dup_existing) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 111 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_sku.clone(): "SKU-003" }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "duplicate against existing row must fail 409: {err_dup_existing}"
    );
    assert!(
        err_dup_existing["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.unique_violation"),
        "expected unique_violation message, got {err_dup_existing}"
    );
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after duplicate-existing 409");

    // 5. Duplicate unique value WITHIN the same batch (rec1 and rec2 both set to SKU-DUP) -> 409 + ZERO writes
    let (st, _, err_dup_in_batch) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_sku.clone(): "SKU-DUP", f_qty.clone(): 112 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_sku.clone(): "SKU-DUP" }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "duplicate within same batch must fail 409: {err_dup_in_batch}"
    );
    assert!(
        err_dup_in_batch["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.unique_violation"),
        "expected unique_violation message, got {err_dup_in_batch}"
    );
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after duplicate-within-batch 409");

    // 6. Invalid integer "abc" (rec1 valid, rec2 invalid) -> 400 + ZERO writes
    let (st, _, err_int) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 113 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_qty.clone(): "abc" }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "invalid integer must fail 400: {err_int}"
    );
    assert_eq!(err_int["code"], json!("VALIDATION_ERROR"));
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after invalid-integer 400");

    // 7. Clearing required field to null (rec1 valid, rec2 clears required title) -> 400 + ZERO writes
    let (st, _, err_req) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 114 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_title.clone(): null }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "clearing required field must fail 400: {err_req}"
    );
    assert!(
        err_req["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.required"),
        "expected required violation, got {err_req}"
    );
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after required-null 400");

    // 8. Overwriting readonly auto_number (rec1 valid, rec2 writes auto_number) -> 400 + ZERO writes
    let (st, _, err_auto) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 115 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_seq.clone(): 999 }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "writing auto_number must fail 400: {err_auto}"
    );
    assert!(
        err_auto["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.system_readonly"),
        "expected system_readonly error, got {err_auto}"
    );
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after readonly-auto_number 400");

    // 9. Overwriting readonly created_at (rec1 valid, rec2 writes created_at) -> 400 + ZERO writes
    let (st, _, err_created) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 116 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_created.clone(): "2020-01-01T00:00:00Z" }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "writing created_at must fail 400: {err_created}"
    );
    assert!(
        err_created["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.system_readonly"),
        "expected system_readonly error, got {err_created}"
    );
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after readonly-created_at 400");

    // 10. Unknown / out-of-range field_uid (rec1 valid, rec2 has bogus field_uid) -> 400 + ZERO writes
    let (st, _, err_unknown) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 117 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { "fld_nonexistent_out_of_range": "boom" }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "unknown field_uid must fail 400: {err_unknown}"
    );
    assert!(
        err_unknown["message"]
            .as_str()
            .unwrap_or("")
            .contains("table.field.unknown"),
        "expected unknown field error, got {err_unknown}"
    );
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after unknown-field 400");

    // 11. Unauthorized editor writes sensitive column in 2nd item (1st item valid) -> 403 + ZERO writes
    let (st, _, err_sens) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&ed_c),
        Some(&ed_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": { f_qty.clone(): 118 }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": { f_secret.clone(): "TAMPERED" }
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "unauthorized sensitive edit in batch must fail 403: {err_sens}"
    );
    assert_eq!(err_sens["message_id"], json!("tables.sensitive.forbidden"));
    let rows = fetch_records(&app, &puid, &tuid, &own_c).await;
    assert_baseline_unchanged(&rows, "after sensitive-forbidden 403");

    // 12. Valid fixed batch: partial merge preserves untouched columns (f_title, f_secret, f_seq),
    //     explicit `null` clears f_notes on rec2, and swaps unique SKUs atomically across rec1 & rec2!
    let (st, _, apply_resp) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": 1,
                    "values": {
                        f_sku.clone(): "SKU-002",
                        f_qty.clone(): "101"
                    }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": 1,
                    "values": {
                        f_sku.clone(): "SKU-001",
                        f_qty.clone(): 202,
                        f_notes.clone(): null
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "valid batch must succeed: {apply_resp}");
    let updated = apply_resp["batch"]["updated"].as_array().unwrap();
    assert_eq!(updated.len(), 2);

    let u1 = find_record(updated, rec1);
    let u2 = find_record(updated, rec2);
    let v1_after_apply = u1["version"].as_i64().unwrap();
    let v2_after_apply = u2["version"].as_i64().unwrap();
    assert_eq!(v1_after_apply, 2);
    assert_eq!(v2_after_apply, 2);

    // Partial merge assertions on returned records + DB reload
    assert_eq!(u1["values"][&f_title], json!("Item A"));
    assert_eq!(u1["values"][&f_sku], json!("SKU-002"));
    assert_eq!(u1["values"][&f_qty], json!(101));
    assert_eq!(u1["values"][&f_notes], json!("keep-note-a"));
    assert_eq!(u1["values"][&f_seq], json!(1));
    assert_eq!(u1["values"][&f_secret], json!("COST-100"));

    assert_eq!(u2["values"][&f_title], json!("Item B"));
    assert_eq!(u2["values"][&f_sku], json!("SKU-001"));
    assert_eq!(u2["values"][&f_qty], json!(202));
    assert!(
        !u2["values"].as_object().unwrap().contains_key(&f_notes),
        "explicit null must clear f_notes on rec2"
    );
    assert_eq!(u2["values"][&f_seq], json!(2));
    assert_eq!(u2["values"][&f_secret], json!("COST-200"));

    // 13. Undo batch using newly returned versions (v2 -> v3) restores exact baseline values
    let (st, _, undo_resp) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": v1_after_apply,
                    "values": {
                        f_sku.clone(): "SKU-001",
                        f_qty.clone(): 10
                    }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": v2_after_apply,
                    "values": {
                        f_sku.clone(): "SKU-002",
                        f_qty.clone(): 20,
                        f_notes.clone(): "keep-note-b"
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "undo batch must succeed: {undo_resp}");
    let undo_updated = undo_resp["batch"]["updated"].as_array().unwrap();
    let v1_after_undo = find_record(undo_updated, rec1)["version"].as_i64().unwrap();
    let v2_after_undo = find_record(undo_updated, rec2)["version"].as_i64().unwrap();
    assert_eq!(v1_after_undo, 3);
    assert_eq!(v2_after_undo, 3);

    let rows_after_undo = fetch_records(&app, &puid, &tuid, &own_c).await;
    let r1_undo = find_record(&rows_after_undo, rec1);
    let r2_undo = find_record(&rows_after_undo, rec2);
    assert_eq!(r1_undo["values"][&f_sku], json!("SKU-001"));
    assert_eq!(r1_undo["values"][&f_qty], json!(10));
    assert_eq!(r1_undo["values"][&f_notes], json!("keep-note-a"));
    assert_eq!(r1_undo["values"][&f_title], json!("Item A"));
    assert_eq!(r2_undo["values"][&f_sku], json!("SKU-002"));
    assert_eq!(r2_undo["values"][&f_qty], json!(20));
    assert_eq!(r2_undo["values"][&f_notes], json!("keep-note-b"));
    assert_eq!(r2_undo["values"][&f_title], json!("Item B"));

    // 14. Redo batch using newly returned versions (v3 -> v4) reapplies exact values
    let (st, _, redo_resp) = send_json(
        &app,
        "POST",
        &batch_url,
        Some(&own_c),
        Some(&own_csrf),
        Some(json!({
            "expected_schema_version": schema_ver,
            "items": [
                {
                    "op": "update",
                    "record_uid": rec1,
                    "expected_version": v1_after_undo,
                    "values": {
                        f_sku.clone(): "SKU-002",
                        f_qty.clone(): 101
                    }
                },
                {
                    "op": "update",
                    "record_uid": rec2,
                    "expected_version": v2_after_undo,
                    "values": {
                        f_sku.clone(): "SKU-001",
                        f_qty.clone(): 202,
                        f_notes.clone(): null
                    }
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "redo batch must succeed: {redo_resp}");
    let redo_updated = redo_resp["batch"]["updated"].as_array().unwrap();
    assert_eq!(find_record(redo_updated, rec1)["version"], json!(4));
    assert_eq!(find_record(redo_updated, rec2)["version"], json!(4));

    let rows_after_redo = fetch_records(&app, &puid, &tuid, &own_c).await;
    let r1_redo = find_record(&rows_after_redo, rec1);
    let r2_redo = find_record(&rows_after_redo, rec2);
    let r3_redo = find_record(&rows_after_redo, rec3);
    assert_eq!(r1_redo["values"][&f_sku], json!("SKU-002"));
    assert_eq!(r1_redo["values"][&f_qty], json!(101));
    assert_eq!(r1_redo["values"][&f_notes], json!("keep-note-a"));
    assert_eq!(r1_redo["values"][&f_title], json!("Item A"));
    assert_eq!(r1_redo["values"][&f_secret], json!("COST-100"));

    assert_eq!(r2_redo["values"][&f_sku], json!("SKU-001"));
    assert_eq!(r2_redo["values"][&f_qty], json!(202));
    assert!(
        !r2_redo["values"]
            .as_object()
            .unwrap()
            .contains_key(&f_notes),
        "redo must re-clear f_notes on rec2"
    );
    assert_eq!(r2_redo["values"][&f_title], json!("Item B"));
    assert_eq!(r2_redo["values"][&f_secret], json!("COST-200"));

    // Uninvolved rec3 remains completely untouched at version 1
    assert_eq!(r3_redo["version"], json!(1));
    assert_eq!(r3_redo["values"][&f_sku], json!("SKU-003"));
    assert_eq!(r3_redo["values"][&f_qty], json!(30));
    assert_eq!(r3_redo["values"][&f_notes], json!("keep-note-c"));
}
