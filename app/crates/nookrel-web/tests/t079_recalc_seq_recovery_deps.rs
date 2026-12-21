//! T079 integration tests: Incremental topological recalculation, monotonic `recalc_seq`
//! out-of-order rejection, stale markers, failure recovery preserving `last_valid_value` &
//! `last_valid_at_ms`, full T064 field dependency checking (Formula + View + Cross-Table
//! Lookup/Rollup) with Replace / Cancel semantics, and sensitive derived & rollup anti-leakage.

#![recursion_limit = "256"]

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::table_formula::{
    CommitOutcome, Decimal128, FormulaValue, allocate_recalc_seq, commit_computed_result,
    read_computed_cell_guarded,
};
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

struct TestCtx {
    app: axum::Router,
    pool: Arc<DbPool>,
    _services: Arc<AppServices>,
    _tmp: TempDirGuard,
    owner_ck: String,
    owner_csrf: String,
    viewer_ck: String,
    viewer_csrf: String,
    prj_uid: String,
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

async fn bootstrap_ctx(tag: &str) -> TestCtx {
    let tmp = TempDirGuard::new(tag);
    let db_path = tmp.0.join("nookrel.sqlite");
    let pool = DbPool::open(&db_path, 1, 32).unwrap();
    let init_tok = format!("init-tok-{tag}");
    let services = Arc::new(
        AppServices::new(pool.clone(), &tmp.0, Some(&init_tok), false, None, None)
            .await
            .unwrap(),
    );
    let state = WebState {
        services: Some(services.clone()),
        ..WebState::default()
    };
    let app = build_router_with_state(state);

    let owner_name = format!("owner_{tag}");
    let viewer_name = format!("viewer_{tag}");
    let (st, _, _) = send_json(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": init_tok,
            "team_name": "Nookrel T079 Team",
            "admin_username": owner_name,
            "admin_password": "Password123!@#"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (owner_ck, owner_csrf) = login_user(&app, &owner_name).await;

    let (st, _, viewer_user) = send_json(
        &app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "username": viewer_name, "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create viewer failed: {viewer_user}"
    );
    let viewer_uid = viewer_user["user_uid"].as_str().unwrap().to_owned();
    let (viewer_ck, viewer_csrf) = login_user(&app, &viewer_name).await;

    let (st, _, prj_body) = send_json(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&owner_ck),
        Some(&owner_csrf),
        Some(json!({ "name": "T079 Recalc & Dependency Workspace" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let prj_uid = prj_body["project"]["project_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, add_mem) = send_json(
        &app,
        "POST",
        &format!("/api/v1/projects/{prj_uid}/members"),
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

    TestCtx {
        app,
        pool,
        _services: services,
        _tmp: tmp,
        owner_ck,
        owner_csrf,
        viewer_ck,
        viewer_csrf,
        prj_uid,
    }
}

fn sensitive_admin_only_policy() -> Value {
    json!({
        "enabled": true,
        "classification": "confidential",
        "allow_view_roles": ["project_admin", "team_owner"],
        "allow_edit_roles": ["project_admin", "team_owner"],
        "allow_export_roles": ["team_owner"],
        "allow_outbound": false,
        "allow_model": false,
        "allow_agent": false
    })
}

impl TestCtx {
    async fn create_table(&self, name: &str, primary_name: &str) -> (String, String) {
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!("/api/v1/projects/{}/tables", self.prj_uid),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({
                "name": name,
                "fields": [{ "name": primary_name, "field_type": "text", "is_primary": true }]
            })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::CREATED,
            "create_table {name} failed: {body}"
        );
        (
            body["table"]["table_uid"].as_str().unwrap().to_owned(),
            body["table"]["primary_field_uid"]
                .as_str()
                .unwrap()
                .to_owned(),
        )
    }

    async fn add_field(&self, table_uid: &str, payload: Value) -> String {
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/fields",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(payload),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "add_field failed: {body}");
        body["field"]["field_uid"].as_str().unwrap().to_owned()
    }

    async fn put_formula(&self, table_uid: &str, field_uid: &str, expression: &str) -> Value {
        let (st, _, body) = send_json(
            &self.app,
            "PUT",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/fields/{field_uid}/formula",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({ "expression": expression })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "put_formula `{expression}` failed: {body}"
        );
        body
    }

    async fn create_record(&self, table_uid: &str, values: Value) -> Value {
        let (st, _, body) = send_json(
            &self.app,
            "POST",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/records",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({ "values": values })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "create_record failed: {body}");
        body["record"].clone()
    }

    async fn update_record(&self, table_uid: &str, record_uid: &str, values: Value) -> Value {
        let (st, _, body) = send_json(
            &self.app,
            "PATCH",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/records/{record_uid}",
                self.prj_uid
            ),
            Some(&self.owner_ck),
            Some(&self.owner_csrf),
            Some(json!({ "values": values })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "update_record failed: {body}");
        body["record"].clone()
    }

    async fn list_records(&self, table_uid: &str, as_viewer: bool) -> (String, Value) {
        let ck = if as_viewer {
            &self.viewer_ck
        } else {
            &self.owner_ck
        };
        let (st, _, raw, body) = send_json_raw(
            &self.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/records",
                self.prj_uid
            ),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "list_records failed: {body}");
        (raw, body)
    }

    async fn get_computed_state(
        &self,
        table_uid: &str,
        record_uid: &str,
        as_viewer: bool,
    ) -> (String, Value) {
        let ck = if as_viewer {
            &self.viewer_ck
        } else {
            &self.owner_ck
        };
        let (st, _, raw, body) = send_json_raw(
            &self.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{table_uid}/records/{record_uid}/computed-state",
                self.prj_uid
            ),
            Some(ck),
            None,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "get_computed_state failed: {body}");
        (raw, body)
    }
}

#[tokio::test]
async fn t079_out_of_order_recalc_seq_stale_marker_failure_recovery() {
    let ctx = bootstrap_ctx("t079_recalc").await;

    let (tbl_uid, fld_title) = ctx.create_table("Orders", "Title").await;
    let fld_price = ctx
        .add_field(
            &tbl_uid,
            json!({ "name": "price", "field_type": "decimal", "config": { "scale": 2 } }),
        )
        .await;
    let fld_divisor = ctx
        .add_field(
            &tbl_uid,
            json!({ "name": "divisor", "field_type": "integer" }),
        )
        .await;
    let fld_unit_rate = ctx
        .add_field(
            &tbl_uid,
            json!({
                "name": "unit_rate",
                "field_type": "formula",
                "config": { "expression": "{price} / {divisor}" }
            }),
        )
        .await;

    // 1. Seed { price: 100, divisor: 2 } -> unit_rate = "50", status = "fresh", last_valid_value = "50"
    let rec = ctx
        .create_record(
            &tbl_uid,
            json!({
                fld_title.clone(): "Order #1",
                fld_price.clone(): "100",
                fld_divisor.clone(): 2
            }),
        )
        .await;
    let rec_uid = rec["record_uid"].as_str().unwrap().to_owned();
    assert_eq!(rec["values"][&fld_unit_rate], json!("50"));
    assert_eq!(
        rec["computed_meta"][&fld_unit_rate]["status"],
        json!("fresh")
    );
    assert_eq!(
        rec["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("50")
    );
    let initial_seq = rec["computed_meta"][&fld_unit_rate]["recalc_seq"]
        .as_i64()
        .unwrap();
    assert!(initial_seq >= 1, "recalc_seq must be monotonic >= 1");
    let initial_valid_at = rec["computed_meta"][&fld_unit_rate]["last_valid_at_ms"]
        .as_i64()
        .unwrap();
    assert!(initial_valid_at > 0);

    // 2. Mark stale via POST .../formulas/recalc { mode: "mark_stale", changed_field_uids: [divisor] }
    let (st, _, stale_resp) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_uid}/formulas/recalc",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "mode": "mark_stale",
            "changed_field_uids": [fld_divisor]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "mark_stale failed: {stale_resp}");
    assert_eq!(stale_resp["mode"], json!("mark_stale"));
    assert!(stale_resp["marked_cells"].as_u64().unwrap() >= 1);

    // Verify GET /records & GET /records/{ruid}/computed-state BOTH preserve status == "stale" + last_valid_value == "50"
    let (_, list_stale) = ctx.list_records(&tbl_uid, false).await;
    let stale_rec = &list_stale["records"][0];
    assert_eq!(stale_rec["values"][&fld_unit_rate], json!("50"));
    assert_eq!(
        stale_rec["computed_meta"][&fld_unit_rate]["status"],
        json!("stale")
    );
    assert_eq!(
        stale_rec["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("50")
    );
    assert_eq!(
        stale_rec["computed_meta"][&fld_unit_rate]["last_valid_at_ms"],
        json!(initial_valid_at)
    );

    let (_, state_stale) = ctx.get_computed_state(&tbl_uid, &rec_uid, false).await;
    assert_eq!(
        state_stale["computed_meta"][&fld_unit_rate]["status"],
        json!("stale")
    );
    assert_eq!(
        state_stale["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("50")
    );

    // 3. Recalc via POST .../formulas/recalc { mode: "recalc" } -> returns to "fresh"
    let (st, _, recalc_resp) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_uid}/formulas/recalc",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "mode": "recalc" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "recalc failed: {recalc_resp}");
    assert_eq!(recalc_resp["mode"], json!("recalc"));
    assert!(recalc_resp["updated_cells"].as_u64().unwrap() >= 1);
    let fresh_seq = recalc_resp["recalc_seq"].as_i64().unwrap();
    assert!(fresh_seq > initial_seq);

    let (_, state_fresh) = ctx.get_computed_state(&tbl_uid, &rec_uid, false).await;
    assert_eq!(
        state_fresh["computed_meta"][&fld_unit_rate]["status"],
        json!("fresh")
    );
    assert_eq!(
        state_fresh["computed_meta"][&fld_unit_rate]["recalc_seq"],
        json!(fresh_seq)
    );
    let fresh_valid_at = state_fresh["computed_meta"][&fld_unit_rate]["last_valid_at_ms"]
        .as_i64()
        .unwrap();

    // 4. Trigger failure: update { divisor: 0 } -> status == "error", last_valid_value ("50") & last_valid_at_ms preserved!
    let err_rec = ctx
        .update_record(&tbl_uid, &rec_uid, json!({ fld_divisor.clone(): 0 }))
        .await;
    assert_eq!(err_rec["values"][&fld_unit_rate]["__error"], json!(true));
    assert_eq!(
        err_rec["values"][&fld_unit_rate]["code"],
        json!("formula.div_by_zero")
    );
    assert_eq!(
        err_rec["computed_meta"][&fld_unit_rate]["status"],
        json!("error")
    );
    assert_eq!(
        err_rec["computed_meta"][&fld_unit_rate]["error_code"],
        json!("formula.div_by_zero")
    );
    assert_eq!(
        err_rec["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("50")
    );
    assert_eq!(
        err_rec["computed_meta"][&fld_unit_rate]["last_valid_at_ms"],
        json!(fresh_valid_at)
    );

    let (_, state_err) = ctx.get_computed_state(&tbl_uid, &rec_uid, false).await;
    assert_eq!(
        state_err["computed_meta"][&fld_unit_rate]["status"],
        json!("error")
    );
    assert_eq!(
        state_err["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("50")
    );
    assert_eq!(
        state_err["computed_meta"][&fld_unit_rate]["last_valid_at_ms"],
        json!(fresh_valid_at)
    );

    // 5. Recover: update { divisor: 4 } -> unit_rate = "25", status = "fresh", error cleared!
    let fixed_rec = ctx
        .update_record(&tbl_uid, &rec_uid, json!({ fld_divisor.clone(): 4 }))
        .await;
    assert_eq!(fixed_rec["values"][&fld_unit_rate], json!("25"));
    assert_eq!(
        fixed_rec["computed_meta"][&fld_unit_rate]["status"],
        json!("fresh")
    );
    assert!(
        fixed_rec["computed_meta"][&fld_unit_rate]
            .get("error_code")
            .is_none()
            || fixed_rec["computed_meta"][&fld_unit_rate]["error_code"] == json!("")
    );
    assert_eq!(
        fixed_rec["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("25")
    );

    // 6. Double edit + OUT-OF-ORDER recalc return:
    //    Allocate seq1 & seq2; commit seq2 FIRST ("200"), then attempt late seq1 ("100")
    //    -> MUST return RejectedStaleSeq and keep "200" in BOTH DB and HTTP API!
    let puid_clone = ctx.prj_uid.clone();
    let tuid_clone = tbl_uid.clone();
    let fuid_clone = fld_unit_rate.clone();
    let ruid_clone = rec_uid.clone();
    let (seq1, seq2) = ctx
        .pool
        .write(move |conn| {
            let project_id: i64 = conn.query_row(
                "SELECT id FROM projects WHERE project_uid = ?1",
                [&puid_clone],
                |r| r.get(0),
            )?;
            let table_id: i64 = conn.query_row(
                "SELECT id FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2",
                (project_id, tuid_clone.as_str()),
                |r| r.get(0),
            )?;
            let field_id: i64 = conn.query_row(
                "SELECT id FROM tbl_fields WHERE table_id = ?1 AND field_uid = ?2",
                (table_id, fuid_clone.as_str()),
                |r| r.get(0),
            )?;
            let record_id: i64 = conn.query_row(
                "SELECT id FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2",
                (table_id, ruid_clone.as_str()),
                |r| r.get(0),
            )?;

            let seq1 = allocate_recalc_seq(conn, project_id)?;
            let seq2 = allocate_recalc_seq(conn, project_id)?;
            assert!(seq2 > seq1);

            // Latest edit (seq2) finishes FIRST -> commits 200
            let out2 = commit_computed_result(
                conn,
                project_id,
                table_id,
                field_id,
                &fuid_clone,
                record_id,
                &ruid_clone,
                seq2,
                &FormulaValue::Number {
                    value: Decimal128::from_i64(200),
                },
                false,
                9_999_999_000,
            )?;
            assert_eq!(out2, CommitOutcome::Committed { recalc_seq: seq2 });

            // Earlier edit (seq1) finishes LATE -> MUST BE REJECTED!
            let out1 = commit_computed_result(
                conn,
                project_id,
                table_id,
                field_id,
                &fuid_clone,
                record_id,
                &ruid_clone,
                seq1,
                &FormulaValue::Number {
                    value: Decimal128::from_i64(100),
                },
                false,
                9_999_999_500,
            )?;
            assert_eq!(
                out1,
                CommitOutcome::RejectedStaleSeq {
                    incoming_seq: seq1,
                    current_seq: seq2
                }
            );

            // DB read confirms only latest version (200 at seq2) was accepted
            let cell = read_computed_cell_guarded(conn, field_id, record_id, true)?
                .expect("cached cell must exist");
            assert_eq!(cell.recalc_seq, seq2);
            assert_eq!(cell.value, json!("200"));
            assert_eq!(cell.last_valid_value, Some(json!("200")));
            Ok((seq1, seq2))
        })
        .await
        .unwrap();
    assert!(seq2 > seq1);

    // Verify HTTP computed-state endpoint ALSO reflects only the latest seq2 ("200")!
    let (_, state_ooo) = ctx.get_computed_state(&tbl_uid, &rec_uid, false).await;
    assert_eq!(
        state_ooo["computed_meta"][&fld_unit_rate]["status"],
        json!("fresh")
    );
    assert_eq!(
        state_ooo["computed_meta"][&fld_unit_rate]["recalc_seq"],
        json!(seq2)
    );
    assert_eq!(
        state_ooo["computed_meta"][&fld_unit_rate]["last_valid_value"],
        json!("200")
    );
}

#[tokio::test]
async fn t079_full_field_dependency_check_replace_and_cancel() {
    let ctx = bootstrap_ctx("t079_deps").await;

    let (tbl_items, fld_item_name) = ctx.create_table("Items", "Item Name").await;
    let (tbl_summary, fld_sum_name) = ctx.create_table("Summary", "Summary Name").await;

    let fld_metric_a = ctx
        .add_field(
            &tbl_items,
            json!({ "name": "metric_a", "field_type": "decimal", "config": { "scale": 2 } }),
        )
        .await;
    let fld_metric_b = ctx
        .add_field(
            &tbl_items,
            json!({ "name": "metric_b", "field_type": "decimal", "config": { "scale": 2 } }),
        )
        .await;

    // 1. Formula referencing {metric_a}
    let fld_formula = ctx
        .add_field(
            &tbl_items,
            json!({
                "name": "metric_double",
                "field_type": "formula",
                "config": { "expression": "{metric_a} * 2" }
            }),
        )
        .await;

    // 2. Saved view filtering & sorting by metric_a
    let (st, _, vw_body) = send_json(
        &ctx.app,
        "POST",
        &format!("/api/v1/projects/{}/tables/{tbl_items}/views", ctx.prj_uid),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "name": "Active Metrics View",
            "view_type": "grid",
            "scope": "shared",
            "config": {
                "filter": {
                    "logic": "and",
                    "nodes": [{
                        "kind": "condition",
                        "field_uid": fld_metric_a,
                        "operator": "gt",
                        "value": 0
                    }]
                },
                "sorts": [{
                    "field_uid": fld_metric_a,
                    "direction": "desc"
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create view failed: {vw_body}");
    let view_uid = vw_body["view"]["view_uid"].as_str().unwrap().to_owned();

    // 3. Cross-table Relation + Lookup + Rollup targeting Items.metric_a
    let (st, _, rel_body) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_summary}/relations",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "name": "Linked Items",
            "target_table_uid": tbl_items,
            "cardinality": "one_to_many",
            "is_bidirectional": true,
            "inverse_field_name": "Parent Summary"
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create relation failed: {rel_body}"
    );
    let fld_rel = rel_body["source_field_uid"].as_str().unwrap().to_owned();

    let fld_lookup = ctx
        .add_field(
            &tbl_summary,
            json!({
                "name": "Lookup Metric",
                "field_type": "lookup",
                "config": {
                    "relation_field_uid": fld_rel,
                    "target_field_uid": fld_metric_a
                }
            }),
        )
        .await;
    let fld_rollup = ctx
        .add_field(
            &tbl_summary,
            json!({
                "name": "Sum Metric",
                "field_type": "rollup",
                "config": {
                    "relation_field_uid": fld_rel,
                    "target_field_uid": fld_metric_a,
                    "op": "sum"
                }
            }),
        )
        .await;

    // Seed item & summary records and link them
    let item_rec = ctx
        .create_record(
            &tbl_items,
            json!({
                fld_item_name.clone(): "Item 1",
                fld_metric_a.clone(): "10.00",
                fld_metric_b.clone(): "35.00"
            }),
        )
        .await;
    let item_uid = item_rec["record_uid"].as_str().unwrap().to_owned();
    assert_eq!(item_rec["values"][&fld_formula], json!("20"));

    let sum_rec = ctx
        .create_record(&tbl_summary, json!({ fld_sum_name.clone(): "Summary 1" }))
        .await;
    let sum_uid = sum_rec["record_uid"].as_str().unwrap().to_owned();

    let (st, _, link_body) = send_json(
        &ctx.app,
        "PUT",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_summary}/records/{sum_uid}/relations/{fld_rel}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "target_record_uids": [item_uid] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "link records failed: {link_body}");

    // 4. Delete preview on metric_a MUST list ALL consumers (formula + view_filter + view_sort + lookup + rollup)
    let (st, _, preview_body) = send_json(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/fields/{fld_metric_a}/delete-preview",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "delete-preview failed: {preview_body}");
    let preview = &preview_body["preview"];
    assert_eq!(preview["can_delete_directly"], json!(false));
    let deps = preview["dependencies"].as_array().unwrap();
    let has_dep = |kind: &str, uid: &str| {
        deps.iter()
            .any(|d| d["consumer_kind"] == kind && d["consumer_uid"] == uid)
    };
    assert!(
        has_dep("formula", &fld_formula),
        "formula consumer missing in delete-preview: {deps:?}"
    );
    assert!(
        has_dep("view_filter", &view_uid),
        "view_filter consumer missing in delete-preview: {deps:?}"
    );
    assert!(
        has_dep("view_sort", &view_uid),
        "view_sort consumer missing in delete-preview: {deps:?}"
    );
    assert!(
        has_dep("lookup", &fld_lookup),
        "cross-table lookup consumer missing in delete-preview: {deps:?}"
    );
    assert!(
        has_dep("rollup", &fld_rollup),
        "cross-table rollup consumer missing in delete-preview: {deps:?}"
    );

    // 5. Cancel / Blocked semantics:
    //    - confirm=false -> 400 BAD_REQUEST
    //    - confirm=true without replacement_field_uid -> 409 CONFLICT
    //    Zero mutations in either case!
    let (st, _, _) = send_json(
        &ctx.app,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/fields/{fld_metric_a}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "confirm": false })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, _) = send_json(
        &ctx.app,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/fields/{fld_metric_a}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Confirm zero mutations after blocked deletes
    let (_, items_still) = ctx.list_records(&tbl_items, false).await;
    assert_eq!(
        items_still["records"][0]["values"][&fld_formula],
        json!("20")
    );

    // 6. Delete WITH replacement_field_uid = metric_b -> succeeds & rewrites ALL consumers!
    let (st, _, del_body) = send_json(
        &ctx.app,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/fields/{fld_metric_a}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "confirm": true,
            "replacement_field_uid": fld_metric_b
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "delete with replacement failed: {del_body}"
    );
    assert_eq!(del_body["result"]["deleted_field_uid"], json!(fld_metric_a));
    assert_eq!(
        del_body["result"]["replaced_with_field_uid"],
        json!(fld_metric_b)
    );
    assert!(
        del_body["result"]["rebound_dependency_count"]
            .as_u64()
            .unwrap()
            >= 5
    );

    // 6a. Formula AST/canonical now references {metric_b} and evaluates using metric_b (35 * 2 = 70)!
    let (st, _, f_after) = send_json(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/fields/{fld_formula}/formula",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let canon = f_after["formula"]["canonical_expression"].as_str().unwrap();
    assert!(
        canon.contains(&fld_metric_b) && !canon.contains(&fld_metric_a),
        "formula canonical_expression not rewritten: {canon}"
    );
    let (_, items_after) = ctx.list_records(&tbl_items, false).await;
    assert_eq!(
        items_after["records"][0]["values"][&fld_formula],
        json!("70")
    );
    assert_eq!(
        items_after["records"][0]["computed_meta"][&fld_formula]["last_valid_value"],
        json!("70")
    );

    // 6b. Saved view filter & sort now reference metric_b!
    let (st, _, views_after) = send_json(
        &ctx.app,
        "GET",
        &format!("/api/v1/projects/{}/tables/{tbl_items}/views", ctx.prj_uid),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let vw = views_after["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["view_uid"] == view_uid)
        .expect("saved view should still exist");
    assert_eq!(
        vw["config"]["filter"]["nodes"][0]["field_uid"],
        json!(fld_metric_b)
    );
    assert_eq!(vw["config"]["sorts"][0]["field_uid"], json!(fld_metric_b));

    // 6c. Cross-table lookup & rollup config now target metric_b and evaluate using metric_b (35)!
    let (st, _, sum_tbl) = send_json(
        &ctx.app,
        "GET",
        &format!("/api/v1/projects/{}/tables/{tbl_summary}", ctx.prj_uid),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sum_fields = sum_tbl["table"]["fields"].as_array().unwrap();
    let lkp_field = sum_fields
        .iter()
        .find(|f| f["field_uid"] == fld_lookup)
        .unwrap();
    let rlp_field = sum_fields
        .iter()
        .find(|f| f["field_uid"] == fld_rollup)
        .unwrap();
    assert_eq!(lkp_field["config"]["target_field_uid"], json!(fld_metric_b));
    assert_eq!(rlp_field["config"]["target_field_uid"], json!(fld_metric_b));

    let (_, sum_after) = ctx.list_records(&tbl_summary, false).await;
    assert_eq!(
        sum_after["records"][0]["values"][&fld_lookup],
        json!(["35.00"])
    );
    assert_eq!(sum_after["records"][0]["values"][&fld_rollup], json!("35"));
}

#[tokio::test]
async fn t079_sensitive_derived_and_rollup_anti_leakage_across_all_channels() {
    let ctx = bootstrap_ctx("t079_sens").await;

    let (tbl_items, fld_item_name) = ctx.create_table("Assets", "Asset Name").await;
    let (tbl_summary, fld_sum_name) = ctx.create_table("RollupDash", "Dash Name").await;

    let fld_secret_cost = ctx
        .add_field(
            &tbl_items,
            json!({
                "name": "secret_cost",
                "field_type": "decimal",
                "config": {
                    "scale": 2,
                    "sensitive_policy": sensitive_admin_only_policy()
                }
            }),
        )
        .await;
    let fld_divisor = ctx
        .add_field(
            &tbl_items,
            json!({ "name": "divisor", "field_type": "integer" }),
        )
        .await;
    let fld_double_secret = ctx
        .add_field(
            &tbl_items,
            json!({
                "name": "double_secret",
                "field_type": "formula",
                "config": { "expression": "({secret_cost} * 2) / {divisor}" }
            }),
        )
        .await;

    // Cross-table relation + sensitive rollup + formula over sensitive rollup
    let (st, _, rel_body) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_summary}/relations",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "name": "Assets",
            "target_table_uid": tbl_items,
            "cardinality": "one_to_many",
            "is_bidirectional": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let fld_rel = rel_body["source_field_uid"].as_str().unwrap().to_owned();

    let fld_sum_secret = ctx
        .add_field(
            &tbl_summary,
            json!({
                "name": "sum_secret",
                "field_type": "rollup",
                "config": {
                    "relation_field_uid": fld_rel,
                    "target_field_uid": fld_secret_cost,
                    "op": "sum"
                }
            }),
        )
        .await;
    let fld_rollup_formula = ctx
        .add_field(
            &tbl_summary,
            json!({ "name": "rollup_x3", "field_type": "formula" }),
        )
        .await;
    ctx.put_formula(&tbl_summary, &fld_rollup_formula, "{sum_secret} * 3")
        .await;

    // Seed secret_cost = 123.45, divisor = 2 -> double_secret = 123.45, sum_secret = 123.45, rollup_x3 = 370.35
    let item_rec = ctx
        .create_record(
            &tbl_items,
            json!({
                fld_item_name.clone(): "Classified Asset",
                fld_secret_cost.clone(): "123.45",
                fld_divisor.clone(): 2
            }),
        )
        .await;
    let item_uid = item_rec["record_uid"].as_str().unwrap().to_owned();
    assert_eq!(item_rec["values"][&fld_double_secret], json!("123.45"));
    assert_eq!(
        item_rec["computed_meta"][&fld_double_secret]["last_valid_value"],
        json!("123.45")
    );

    let sum_rec = ctx
        .create_record(&tbl_summary, json!({ fld_sum_name.clone(): "Exec Rollup" }))
        .await;
    let sum_uid = sum_rec["record_uid"].as_str().unwrap().to_owned();
    let (st, _, _) = send_json(
        &ctx.app,
        "PUT",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_summary}/records/{sum_uid}/relations/{fld_rel}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "target_record_uids": [item_uid] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Admin verifies rollup & derived formula values
    let (_, sum_admin) = ctx.list_records(&tbl_summary, false).await;
    assert_eq!(
        sum_admin["records"][0]["values"][&fld_sum_secret],
        json!("123.45")
    );
    assert_eq!(
        sum_admin["records"][0]["values"][&fld_rollup_formula],
        json!("370.35")
    );

    // Trigger error on double_secret AFTER it had a valid cached value ("123.45")!
    let err_admin = ctx
        .update_record(&tbl_items, &item_uid, json!({ fld_divisor.clone(): 0 }))
        .await;
    assert_eq!(
        err_admin["computed_meta"][&fld_double_secret]["status"],
        json!("error")
    );
    assert_eq!(
        err_admin["computed_meta"][&fld_double_secret]["last_valid_value"],
        json!("123.45")
    );

    // Also mark rollup_x3 stale on Summary so we test stale-cache anti-leakage too!
    let (st, _, _) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_summary}/formulas/recalc",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "mode": "mark_stale" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // =========================================================================
    // Unauthorized VIEWER anti-leakage checks across ALL endpoints & channels!
    // =========================================================================

    // 1. GET /records on Items (error state with cached last_valid_value)
    let (raw_list_v, list_v) = ctx.list_records(&tbl_items, true).await;
    assert!(
        !raw_list_v.contains("123.45"),
        "GET /records leaked secret or last_valid_value: {raw_list_v}"
    );
    let rec_v = &list_v["records"][0];
    assert_eq!(
        rec_v["values"][&fld_double_secret],
        json!({ "__redacted": true, "reason": "sensitive_source" })
    );
    assert_eq!(
        rec_v["computed_meta"][&fld_double_secret]["status"],
        json!("redacted")
    );
    assert!(
        rec_v["computed_meta"][&fld_double_secret]
            .get("last_valid_value")
            .is_none()
    );
    assert!(
        rec_v["computed_meta"][&fld_double_secret]
            .get("last_valid_at_ms")
            .is_none()
    );

    // 2. POST /records/query on Items
    let (st, _, raw_query_v, query_v) = send_json_raw(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/records/query",
            ctx.prj_uid
        ),
        Some(&ctx.viewer_ck),
        Some(&ctx.viewer_csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "query_records failed: {raw_query_v}");
    assert!(
        !raw_query_v.contains("123.45"),
        "POST /records/query leaked secret: {raw_query_v}"
    );
    assert_eq!(
        query_v["records"][0]["computed_meta"][&fld_double_secret]["status"],
        json!("redacted")
    );
    assert!(
        query_v["records"][0]["computed_meta"][&fld_double_secret]
            .get("last_valid_value")
            .is_none()
    );

    // 3. GET /records/{ruid} (get_record_detail) on Items
    let (st, _, raw_detail_v, detail_v) = send_json_raw(
        &ctx.app,
        "GET",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_items}/records/{item_uid}",
            ctx.prj_uid
        ),
        Some(&ctx.viewer_ck),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "get_record_detail failed: {raw_detail_v}"
    );
    assert!(
        !raw_detail_v.contains("123.45"),
        "GET /records/{{ruid}} leaked secret: {raw_detail_v}"
    );
    assert_eq!(
        detail_v["record"]["computed_meta"][&fld_double_secret]["status"],
        json!("redacted")
    );
    assert!(
        detail_v["record"]["computed_meta"][&fld_double_secret]
            .get("last_valid_value")
            .is_none()
    );

    // 4. GET /records/{ruid}/computed-state on Items (error) AND Summary (stale)
    let (raw_state_items_v, state_items_v) =
        ctx.get_computed_state(&tbl_items, &item_uid, true).await;
    assert!(
        !raw_state_items_v.contains("123.45"),
        "computed-state on Items leaked secret: {raw_state_items_v}"
    );
    assert_eq!(
        state_items_v["computed_meta"][&fld_double_secret]["status"],
        json!("redacted")
    );
    assert!(
        state_items_v["computed_meta"][&fld_double_secret]
            .get("last_valid_value")
            .is_none()
    );
    assert!(
        state_items_v["computed_meta"][&fld_double_secret]
            .get("last_valid_at_ms")
            .is_none()
    );

    let (raw_state_sum_v, state_sum_v) = ctx.get_computed_state(&tbl_summary, &sum_uid, true).await;
    assert!(
        !raw_state_sum_v.contains("123.45") && !raw_state_sum_v.contains("370.35"),
        "computed-state on stale Summary leaked secret: {raw_state_sum_v}"
    );
    assert_eq!(
        state_sum_v["computed_meta"][&fld_rollup_formula]["status"],
        json!("redacted")
    );
    assert!(
        state_sum_v["computed_meta"][&fld_rollup_formula]
            .get("last_valid_value")
            .is_none()
    );

    // 5. GET /records/channel-view across export, agent, outbound, model on BOTH Items & Summary
    for ch in ["export", "agent", "outbound", "model"] {
        let (st, _, raw_ch_items, ch_items) = send_json_raw(
            &ctx.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{tbl_items}/records/channel-view?channel={ch}",
                ctx.prj_uid
            ),
            Some(&ctx.viewer_ck),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "channel-view items ch={ch} failed: {raw_ch_items}"
        );
        assert!(
            !raw_ch_items.contains("123.45"),
            "channel={ch} on Items leaked secret: {raw_ch_items}"
        );
        let item_row = &ch_items["records"][0];
        assert!(
            item_row["values"].get(&fld_double_secret).is_none(),
            "channel={ch} must omit sensitive formula from values"
        );
        assert!(
            item_row
                .get("computed_meta")
                .and_then(|m| m.get(&fld_double_secret))
                .is_none(),
            "channel={ch} must omit sensitive formula from computed_meta"
        );

        let (st, _, raw_ch_sum, ch_sum) = send_json_raw(
            &ctx.app,
            "GET",
            &format!(
                "/api/v1/projects/{}/tables/{tbl_summary}/records/channel-view?channel={ch}",
                ctx.prj_uid
            ),
            Some(&ctx.viewer_ck),
            None,
            None,
        )
        .await;
        assert_eq!(
            st,
            StatusCode::OK,
            "channel-view summary ch={ch} failed: {raw_ch_sum}"
        );
        assert!(
            !raw_ch_sum.contains("123.45") && !raw_ch_sum.contains("370.35"),
            "channel={ch} on Summary leaked secret rollup/formula: {raw_ch_sum}"
        );
        let sum_row = &ch_sum["records"][0];
        assert!(
            sum_row["values"].get(&fld_sum_secret).is_none(),
            "channel={ch} must omit sensitive rollup from values"
        );
        assert!(
            sum_row["values"].get(&fld_rollup_formula).is_none(),
            "channel={ch} must omit formula over sensitive rollup from values"
        );
        assert!(
            sum_row
                .get("computed_meta")
                .and_then(|m| m.get(&fld_rollup_formula))
                .is_none(),
            "channel={ch} must omit formula over sensitive rollup from computed_meta"
        );
    }
}

#[tokio::test]
async fn t079_field_replace_cycle_rejected_and_sensitive_relation_edit_forbidden() {
    let ctx = bootstrap_ctx("t079_sec").await;

    // Create a non-admin editor member in the project.
    let (st, _, ed_user) = send_json(
        &ctx.app,
        "POST",
        "/api/v1/auth/admin/users",
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "username": "editor_t079_sec", "password": "Password123!@#" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create editor failed: {ed_user}");
    let ed_uid = ed_user["user_uid"].as_str().unwrap().to_owned();
    let (st, _, add_m) = send_json(
        &ctx.app,
        "POST",
        &format!("/api/v1/projects/{}/members", ctx.prj_uid),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "subject_uid": ed_uid, "role": "editor" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "add editor member failed: {add_m}");
    let (editor_ck, editor_csrf) = login_user(&ctx.app, "editor_t079_sec").await;

    // 1. Field delete replacement attempting to replace `amount` with its consumer formula `rate` -> 409 cycle detected
    let (tbl_pricing, fld_pricing_name) = ctx.create_table("Pricing", "Item").await;
    let fld_amount = ctx
        .add_field(
            &tbl_pricing,
            json!({ "name": "amount", "field_type": "integer" }),
        )
        .await;
    let fld_rate = ctx
        .add_field(
            &tbl_pricing,
            json!({
                "name": "rate",
                "field_type": "formula",
                "config": { "expression": "{amount} * 2" }
            }),
        )
        .await;
    let pricing_rec = ctx
        .create_record(
            &tbl_pricing,
            json!({ fld_pricing_name: "SKU-1", fld_amount.clone(): 10 }),
        )
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, del_body) = send_json(
        &ctx.app,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_pricing}/fields/{fld_amount}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "confirm": true,
            "replacement_field_uid": fld_rate
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "replacing field with its consumer formula must return 409 CONFLICT: {del_body}"
    );
    assert_eq!(
        del_body["message"]
            .as_str()
            .or_else(|| del_body["detail"].as_str()),
        Some("table.formula.cycle_detected"),
        "expected cycle_detected error in {del_body}"
    );

    // Verify zero mutations: `amount` still exists and `rate` still evaluates to 20.
    let (st, _, tbl_after) = send_json(
        &ctx.app,
        "GET",
        &format!("/api/v1/projects/{}/tables/{tbl_pricing}", ctx.prj_uid),
        Some(&ctx.owner_ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        tbl_after["table"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field_uid"] == fld_amount),
        "amount field must remain untouched after cycle rejection"
    );
    let (_, recs_after) = ctx.list_records(&tbl_pricing, false).await;
    assert_eq!(recs_after["records"][0]["values"][&fld_rate], json!("20"));

    // 2. Relation link mutation by non-admin Editor on admin-only sensitive relation field -> 403
    let (tbl_vendors, fld_vendor_name) = ctx.create_table("Vendors", "Vendor").await;
    let vendor_rec = ctx
        .create_record(&tbl_vendors, json!({ fld_vendor_name: "Secret Corp" }))
        .await["record_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _, rel_body) = send_json(
        &ctx.app,
        "POST",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_pricing}/relations",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "name": "secret_vendor",
            "target_table_uid": tbl_vendors,
            "cardinality": "many_to_many",
            "is_bidirectional": false
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "create relation failed: {rel_body}"
    );
    let fld_rel = rel_body["source_field_uid"].as_str().unwrap().to_owned();

    // Mark the relation field as admin-only sensitive.
    let (st, _, upd_rel) = send_json(
        &ctx.app,
        "PATCH",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_pricing}/fields/{fld_rel}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({
            "config": {
                "target_table_uid": tbl_vendors,
                "cardinality": "many_to_many",
                "is_bidirectional": false,
                "sensitive_policy": sensitive_admin_only_policy()
            }
        })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "patch relation sensitive policy failed: {upd_rel}"
    );

    // Non-admin Editor PUT relation link -> 403 FORBIDDEN
    let (st, _, ed_put) = send_json(
        &ctx.app,
        "PUT",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_pricing}/records/{pricing_rec}/relations/{fld_rel}",
            ctx.prj_uid
        ),
        Some(&editor_ck),
        Some(&editor_csrf),
        Some(json!({ "target_record_uids": [vendor_rec] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "non-admin editor mutating sensitive relation field must be 403: {ed_put}"
    );

    // Admin PUT succeeds -> 200 OK
    let (st, _, own_put) = send_json(
        &ctx.app,
        "PUT",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_pricing}/records/{pricing_rec}/relations/{fld_rel}",
            ctx.prj_uid
        ),
        Some(&ctx.owner_ck),
        Some(&ctx.owner_csrf),
        Some(json!({ "target_record_uids": [vendor_rec] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "admin mutating sensitive relation failed: {own_put}"
    );

    // Non-admin Editor DELETE (unlink) relation link -> 403 FORBIDDEN
    let (st, _, ed_del) = send_json(
        &ctx.app,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/tables/{tbl_pricing}/records/{pricing_rec}/relations/{fld_rel}",
            ctx.prj_uid
        ),
        Some(&editor_ck),
        Some(&editor_csrf),
        Some(json!({ "target_record_uids": [vendor_rec] })),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "non-admin editor unlinking sensitive relation field must be 403: {ed_del}"
    );
}
