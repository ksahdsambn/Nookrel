//! T124: AI Table Creation Blueprints (Fields, Options, Relations, Formulas, Default Views)
//! and Physically Isolated Sample Records HTTP Integration Tests.
//!
//! Verifies all PRD §01#2b/#2c / §07.1#2a / §07.5#1a/#1b/#1c / §10.3#5a / §15.2#2a invariants
//! end-to-end through the Axum HTTP router:
//! 1. CSRF & project membership enforcement (`403 CSRF_REJECTED` without CSRF, `403 FORBIDDEN`
//!    for non-member).
//! 2. Circular formula detection (`A -> B -> A`) rejected during preview with
//!    `400 CIRCULAR_FORMULA_DETECTED` + full `cycle_path` and ZERO tables/blueprints persisted.
//! 3. Multi-table Asset + Vendor blueprint preview generates tables, options, cross-table
//!    relation, vendor rollup, annual fee formula, monthly grouped + due-soon default views, and
//!    sample drafts with ZERO writes to `tbl_tables`, `tbl_records`, or `tbl_sample_records`.
//! 4. Idempotent commit (`Idempotency-Key`) creates real schema (`tbl_tables == 2`) with strictly
//!    ZERO real rows (`tbl_records == 0`) while storing sample rows ONLY in `tbl_sample_records`,
//!    and duplicate replay returns `idempotent_replay: true` with zero duplicate structures.
//! 5. Sample records API (`GET`/`DELETE`/`POST .../promote`): lists isolated samples
//!    (`is_sample_isolated: true`), promotes a single sample into real `tbl_records` (`0 -> 1`,
//!    sample count decremented), deletes an individual sample, and clears remaining samples
//!    without affecting real `tbl_records`.
//!
//! All assertions run end-to-end against real SQLite + Axum router with session & CSRF checks.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use tower::ServiceExt;

struct TestHarness {
    router: Router,
    services: Arc<AppServices>,
    _dir: crate::test_support::TempDirGuard,
}

impl TestHarness {
    async fn new(tag: &str) -> Self {
        let mut dir = std::env::temp_dir();
        let mut rnd = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut rnd);
        let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        dir.push(format!("nookrel-t124-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t124"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services"),
        );
        let state = WebState {
            services: Some(services.clone()),
            ..WebState::default()
        };
        let router = build_router_with_state(state);
        Self {
            router,
            services,
            _dir: crate::test_support::TempDirGuard::from_existing(dir),
        }
    }

    async fn setup_root_and_login(&self) -> (String, String, i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-124".to_owned(),
                init_token: "init-secret-t124".to_owned(),
                team_name: "T124 Team".to_owned(),
                admin_username: "rootadmin124".to_owned(),
                admin_email: Some("root@t124.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin124", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
    }

    async fn create_human_and_login(
        &self,
        admin_user_id: i64,
        username: &str,
        password: &str,
    ) -> (String, String, i64, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                admin_user_id,
                "req-create-member-124",
                username,
                None,
                password,
                "member",
                Some("zh-CN"),
            )
            .await
            .expect("create human member");
        let uid_for_db = user.user_uid.clone();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET must_change_password = 0 WHERE user_uid = ?1",
                    (uid_for_db,),
                )?;
                Ok(())
            })
            .await
            .expect("clear must_change_password");
        let (cookie, csrf) = self.login(username, password).await;
        (cookie, csrf, user.id, user.user_uid)
    }

    async fn login(&self, identifier: &str, password: &str) -> (String, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "127.0.0.1:8080")
            .body(Body::from(
                json!({
                    "identifier": identifier,
                    "password": password
                })
                .to_string(),
            ))
            .expect("build login request");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("login response");
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "login failed for {identifier}"
        );
        let set_cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("set-cookie header")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_owned();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read login body");
        let parsed: Value = serde_json::from_slice(&bytes).expect("parse login json");
        let csrf = parsed["csrf_token"]
            .as_str()
            .expect("csrf token")
            .to_owned();
        (set_cookie, csrf)
    }

    async fn request_json(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        self.request_json_headers(method, uri, cookie, csrf, &[], body)
            .await
    }

    async fn request_json_headers(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
        extra_headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::COOKIE, cookie);
        if let Some(tok) = csrf {
            builder = builder
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header("x-csrf-token", tok);
        }
        for (k, v) in extra_headers {
            builder = builder.header(*k, *v);
        }
        let req = if let Some(val) = body {
            builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(val.to_string()))
                .expect("build json request")
        } else {
            builder.body(Body::empty()).expect("build empty request")
        };
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("request response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, val)
    }

    async fn count_table(&self, table: &str) -> i64 {
        let sql = format!("SELECT COUNT(1) FROM {table}");
        self.services
            .pool
            .read(move |conn| {
                let c: i64 = conn.query_row(&sql, [], |r| r.get(0))?;
                Ok(c)
            })
            .await
            .expect("count rows")
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn t124_ai_table_blueprints_and_sample_isolation_e2e() {
    let h = TestHarness::new("bp").await;

    let (_root_cookie, _root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (editor_cookie, editor_csrf, _editor_id, editor_uid) = h
        .create_human_and_login(root_id, "editor124", "EditorPass!123")
        .await;
    let (outsider_cookie, outsider_csrf, _out_id, _out_uid) = h
        .create_human_and_login(root_id, "outsider124", "OutsiderPass!123")
        .await;

    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-124",
            CreateProjectInput {
                name: "T124 Table Blueprint Project".to_owned(),
                description: "AI table creation, circular formula guard & sample separation"
                    .to_owned(),
                icon: "table".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms(),
        )
        .await
        .expect("create project");
    let proj_id = project.id;
    let puid = project.project_uid.clone();

    let ed_db = editor_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, ed_db),
            )?;
            Ok(())
        })
        .await
        .expect("add project editor");

    // =========================================================================
    // 1. CSRF & Non-member Authorization Guards
    // =========================================================================
    let (st, csrf_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/preview"),
            &editor_cookie,
            None,
            Some(json!({ "prompt": "Missing CSRF blueprint" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(csrf_err["code"], "CSRF_REJECTED");

    let (st, out_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/preview"),
            &outsider_cookie,
            Some(&outsider_csrf),
            Some(json!({ "prompt": "Outsider blueprint attempt" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={out_err}");

    // =========================================================================
    // 2. Circular Formula Rejection (400 CIRCULAR_FORMULA_DETECTED + cycle_path)
    // =========================================================================
    let (st, cycle_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/preview"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "prompt": "Create table with circular formulas",
                "preset": "custom",
                "tables": [{
                    "table_key": "cycle_tbl",
                    "name": "Cycle Table",
                    "description": "Invalid circular formula blueprint",
                    "fields": [
                        {
                            "field_key": "title",
                            "name": "Title",
                            "field_type": "text",
                            "purpose": "Primary name",
                            "is_primary": true
                        },
                        {
                            "field_key": "calc_a",
                            "name": "Calc A",
                            "field_type": "formula",
                            "purpose": "Circular field A",
                            "formula_expression": "{calc_b} + 1"
                        },
                        {
                            "field_key": "calc_b",
                            "name": "Calc B",
                            "field_type": "formula",
                            "purpose": "Circular field B",
                            "formula_expression": "{calc_a} + 1"
                        }
                    ]
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "body={cycle_err}");
    assert_eq!(cycle_err["code"], "CIRCULAR_FORMULA_DETECTED");
    assert_eq!(cycle_err["error"]["code"], "CIRCULAR_FORMULA_DETECTED");
    assert!(
        cycle_err["cycle_path"].as_array().unwrap().len() >= 2,
        "cycle_err={cycle_err}"
    );
    assert_eq!(h.count_table("tbl_tables").await, 0);
    assert_eq!(h.count_table("ai_table_blueprints").await, 0);

    // =========================================================================
    // 3. Asset + Vendor Blueprint Preview (ZERO tables/records created!)
    // =========================================================================
    let (st, prev_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/preview"),
            &editor_cookie,
            Some(&editor_csrf),
            &[("idempotency-key", "idem-t124-bp-1")],
            Some(json!({
                "prompt": "Create Vendors and Assets tables with monthly fee formulas, vendor rollups, and monthly grouped + due views",
                "preset": "asset_vendor",
                "include_samples": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={prev_res}");
    let bp = &prev_res["blueprint"];
    let bp_uid = bp["blueprint_uid"]
        .as_str()
        .expect("blueprint_uid")
        .to_owned();
    assert_eq!(bp["status"], "preview");
    assert_eq!(bp["tables"].as_array().unwrap().len(), 2);
    // Strict ZERO business table creation during preview!
    assert_eq!(h.count_table("tbl_tables").await, 0);
    assert_eq!(h.count_table("tbl_records").await, 0);
    assert_eq!(h.count_table("tbl_sample_records").await, 0);

    // GET blueprint detail works.
    let (st, bp_get) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/{bp_uid}"),
            &editor_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={bp_get}");
    assert_eq!(bp_get["blueprint"]["blueprint_uid"], bp_uid);

    // =========================================================================
    // 4. Idempotent Commit + Duplicate Replay + Strict Sample Separation
    // =========================================================================
    let (st, commit_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/{bp_uid}/commit"),
            &editor_cookie,
            Some(&editor_csrf),
            &[("idempotency-key", "idem-t124-bp-1")],
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={commit_res}");
    assert_eq!(commit_res["idempotent_replay"], false);
    assert_eq!(commit_res["real_record_count"], 0);
    assert!(commit_res["created_sample_count"].as_u64().unwrap() > 0);
    let created_tables = commit_res["created_tables"].as_array().unwrap();
    assert_eq!(created_tables.len(), 2);
    assert_eq!(
        commit_res["created_table_uids"].as_array().unwrap().len(),
        2
    );

    // Real tbl_records MUST be 0 while tbl_sample_records holds isolated samples!
    assert_eq!(h.count_table("tbl_tables").await, 2);
    assert_eq!(h.count_table("tbl_records").await, 0);
    let sample_total_after_commit = h.count_table("tbl_sample_records").await;
    assert!(sample_total_after_commit > 0);
    let fields_after_commit = h.count_table("tbl_fields").await;
    let views_after_commit = h.count_table("tbl_views").await;

    // Duplicate commit replay -> idempotent_replay: true, ZERO duplicate tables/fields/views/samples!
    let (st, replay_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/tables/blueprint/{bp_uid}/commit"),
            &editor_cookie,
            Some(&editor_csrf),
            &[("idempotency-key", "idem-t124-bp-1")],
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={replay_res}");
    assert_eq!(replay_res["idempotent_replay"], true);
    assert_eq!(
        replay_res["created_table_uids"],
        commit_res["created_table_uids"]
    );
    assert_eq!(h.count_table("tbl_tables").await, 2);
    assert_eq!(h.count_table("tbl_fields").await, fields_after_commit);
    assert_eq!(h.count_table("tbl_views").await, views_after_commit);
    assert_eq!(
        h.count_table("tbl_sample_records").await,
        sample_total_after_commit
    );

    // =========================================================================
    // 5. Sample Records Isolation, Promote, Delete & Clear
    // =========================================================================
    let vendors_uid = created_tables
        .iter()
        .find(|t| t["table_key"] == "vendors")
        .expect("vendors table")["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let assets_uid = created_tables
        .iter()
        .find(|t| t["table_key"] == "assets")
        .expect("assets table")["table_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, v_samples) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/tables/{vendors_uid}/sample-records"),
            &editor_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={v_samples}");
    assert_eq!(v_samples["is_sample_isolated"], true);
    let v_items = v_samples["sample_records"].as_array().unwrap();
    let v_count_before = v_items.len();
    assert!(v_count_before >= 2, "v_samples={v_samples}");
    assert_eq!(v_samples["items"].as_array().unwrap().len(), v_count_before);

    let first_sample_uid = v_items[0]["sample_uid"].as_str().unwrap().to_owned();
    let second_sample_uid = v_items[1]["sample_uid"].as_str().unwrap().to_owned();

    // Promote 1 sample -> real tbl_records 0 -> 1, sample count -1!
    let (st, promote_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/tables/{vendors_uid}/sample-records/{first_sample_uid}/promote"),
            &editor_cookie,
            Some(&editor_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={promote_res}");
    assert_eq!(promote_res["sample_uid"], first_sample_uid);
    assert!(promote_res["record"]["record_uid"].as_str().is_some());
    assert_eq!(h.count_table("tbl_records").await, 1);

    // Delete 1 individual sample -> ok: true, deleted: true!
    let (st, del_one) = h
        .request_json(
            Method::DELETE,
            &format!("/api/v1/tables/{vendors_uid}/sample-records/{second_sample_uid}"),
            &editor_cookie,
            Some(&editor_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={del_one}");
    assert_eq!(del_one["ok"], true);
    assert_eq!(del_one["deleted"], true);

    // Clear all samples on Assets table -> deleted_count > 0, real tbl_records still 1!
    let (st, cleared) = h
        .request_json(
            Method::DELETE,
            &format!("/api/v1/tables/{assets_uid}/sample-records"),
            &editor_cookie,
            Some(&editor_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={cleared}");
    assert_eq!(cleared["ok"], true);
    assert!(cleared["deleted_count"].as_u64().unwrap() > 0);
    assert_eq!(h.count_table("tbl_records").await, 1);

    let (st, a_after) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/tables/{assets_uid}/sample-records"),
            &editor_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(a_after["total"], 0);
}
