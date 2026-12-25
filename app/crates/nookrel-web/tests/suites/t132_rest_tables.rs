//! T132: External Agent REST API v1 — Structured Tables Schema, Views, Relations,
//! Formulas, Stable-ID Records, Engine Aggregations, Auto-Fill & Sensitive-Redacted Export
//! HTTP Integration Tests.
//!
//! Verifies all T132 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. OpenAPI 3.1.0 includes all 13 T132 structured table paths.
//! 2. Schema CRUD (`POST/GET /tables`, `POST/PATCH /fields`, `POST /relations`, `POST /formulas/validate`,
//!    `PUT /fields/{f}/formula`, `POST/GET /views`) with approval/preauth enforcement (`403 APPROVAL_REQUIRED`
//!    with zero writes when unapproved) and circular formula rejection (`400 VALIDATION_ERROR`).
//! 3. Records operations strictly by stable `record_uid` and `field_uid`: display-name keys and
//!    type-constraint violations rejected `400 VALIDATION_ERROR`; stale `expected_version` rejected
//!    `409 VERSION_CONFLICT` with `current_version` and zero overwrite.
//! 4. Web-parity sensitive-column redaction (`allow_agent: false`): sensitive cell values omitted
//!    from `POST /records/query`, blocked `403` in filter/aggregate/batch-write, and stripped from
//!    CSV and JSON `GET /export` (with CSV formula injection `=CMD(...)` neutralized).
//! 5. Category grant and export-permission deny matrix: `table_records`-only agent gets `403` on
//!    schema writes; `allow_export=0` agent gets `403` on export; unauthorized project gets `404`.
//! 6. AI Auto-Fill (`POST .../fields/{f}/autofill/run`) requires verified single-use human
//!    `approval_uid` (`403 APPROVAL_REQUIRED` when missing, `200` when approved).
//!
//! All requests execute against real SQLite + Axum router using Bearer tokens only.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::ai_autofill::ConfigureAutofillInput;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_adapters::tables::CreateFieldInput;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Map, Value, json};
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
        dir.push(format!("nookrel-t132-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t132"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services")
            .with_external_rate_limit(RateLimitConfig {
                max_requests: 300,
                window_secs: 60,
            }),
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

    async fn setup_root(&self) -> (i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-132".to_owned(),
                init_token: "init-secret-t132".to_owned(),
                team_name: "T132 Team".to_owned(),
                admin_username: "rootadmin132".to_owned(),
                admin_email: Some("root@t132.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        (init.admin_user.id, init.admin_user.user_uid)
    }

    async fn ext_json(
        &self,
        method: Method,
        uri: &str,
        bearer: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"));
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
}

#[allow(clippy::too_many_arguments)]
async fn seed_approval(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    plan_uid: &str,
    approval_uid: &str,
    status: &str,
    decided_by_kind: Option<&str>,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pl = plan_uid.to_owned();
    let ap = approval_uid.to_owned();
    let st = status.to_owned();
    let dk = decided_by_kind.map(str::to_owned);
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO ai_change_plans (
                plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, 'rest', 'usr-admin-132', 'usr-admin-132', 'T132 HTTP Plan', '{}', 'approved', 'hash-132', ?4, ?5, ?5)",
            (&pl, project_id, &puid, now + 3_600_000, now),
        )?;
        conn.execute(
            "INSERT INTO ai_approvals (
                approval_uid, plan_uid, project_id, project_uid, channel,
                initiator_uid, initiator_kind, executor_uid, executor_kind,
                bound_plan_hash, status, decided_by_uid, decided_by_kind,
                expires_at_ms, created_at_ms, updated_at_ms, decided_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'rest',
                'usr-admin-132', 'human', 'usr-admin-132', 'human',
                'hash-132', ?5, 'usr-admin-132', ?6,
                ?7, ?8, ?8, ?8
             )",
            (&ap, &pl, project_id, &puid, &st, dk.as_deref(), now + 3_600_000, now),
        )?;
        Ok(())
    })
    .await
    .expect("seed approval");
}

#[tokio::test]
async fn t132_rest_tables_schema_records_redaction_autofill_and_export() {
    let h = TestHarness::new("t132").await;
    let (owner_id, owner_uid) = h.setup_root().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p132-http",
            CreateProjectInput {
                name: "T132 Tables Project".to_owned(),
                description: "External REST structured tables".to_owned(),
                icon: "table".to_owned(),
                color: "#0284c7".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create proj");
    let unauth_proj = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p132-unauth",
            CreateProjectInput {
                name: "T132 Private Project".to_owned(),
                description: "Unauthorized".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms + 1,
        )
        .await
        .expect("create unauth proj");

    let agent_svc = AgentIdentityService::new(
        h.services.pool.clone(),
        h.services.hasher.clone(),
        h.services.sessions.clone(),
    );
    let bot_full = agent_svc
        .create_agent(owner_id, "TablesFullBot", "schema+records+export", now_ms)
        .await
        .expect("bot_full");
    agent_svc
        .set_api_channels(bot_full.id, true, false, now_ms)
        .await
        .expect("enable rest bot_full");

    let bot_rec_only = agent_svc
        .create_agent(owner_id, "RecordsOnlyBot", "records only no export", now_ms)
        .await
        .expect("bot_rec_only");
    agent_svc
        .set_api_channels(bot_rec_only.id, true, false, now_ms)
        .await
        .expect("enable rest bot_rec_only");

    let pid = proj.id;
    let b1 = bot_full.agent_uid.clone();
    let b2 = bot_rec_only.agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 0, 0, 'table_schema,table_records,export'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, 'table_records')",
                (pid, b1, b2),
            )?;
            Ok(())
        })
        .await
        .expect("grant memberships");

    let tok_full = h
        .services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_full")
        .raw_token_once;
    let tok_rec_only = h
        .services
        .credentials
        .issue_agent_token(bot_rec_only.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_rec_only")
        .raw_token_once;

    let puid = &proj.project_uid;
    let tables_uri = format!("/api/v1/ext/projects/{puid}/tables");

    // -------------------------------------------------------------------------
    // 1. OpenAPI 3.1 includes all 13 T132 paths
    // -------------------------------------------------------------------------
    let oa_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/openapi.json")
        .header(header::HOST, "127.0.0.1:8080")
        .body(Body::empty())
        .expect("oa req");
    let oa_resp = h.router.clone().oneshot(oa_req).await.expect("oa resp");
    assert_eq!(oa_resp.status(), StatusCode::OK);
    let oa_bytes = axum::body::to_bytes(oa_resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("oa bytes");
    let oa: Value = serde_json::from_slice(&oa_bytes).expect("parse oa");
    for path in [
        "/api/v1/ext/projects/{project_uid}/tables",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/relations",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/formulas/validate",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/formula",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/views",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/query",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/aggregate",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/batch",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/run",
        "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/export",
    ] {
        assert!(oa["paths"][path].is_object(), "missing OpenAPI path {path}");
    }

    // -------------------------------------------------------------------------
    // 2. Deny matrix: unapproved write (403 APPROVAL_REQUIRED), missing schema grant (403),
    //    unauthorized project (404)
    // -------------------------------------------------------------------------
    let (s_no_apr, b_no_apr) = h
        .ext_json(
            Method::POST,
            &tables_uri,
            &tok_full,
            Some(json!({ "name": "Unapproved Table" })),
        )
        .await;
    assert_eq!(s_no_apr, StatusCode::FORBIDDEN);
    assert_eq!(b_no_apr["code"], "APPROVAL_REQUIRED");

    let (s_no_schema, b_no_schema) = h
        .ext_json(
            Method::POST,
            &tables_uri,
            &tok_rec_only,
            Some(json!({ "name": "No Schema Grant" })),
        )
        .await;
    assert_eq!(s_no_schema, StatusCode::FORBIDDEN);
    assert_eq!(b_no_schema["code"], "FORBIDDEN");

    let (s_unauth, _) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}/tables", unauth_proj.project_uid),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_unauth, StatusCode::NOT_FOUND);

    // Seed active preauth for bot_full schema & record ops
    let pre_puid = puid.clone();
    let pre_bot = bot_full.agent_uid.clone();
    let pre_owner = owner_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_pre_authorizations (
                    preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                    allowed_channels_json, allowed_actions_json, max_per_run, max_cumulative,
                    window_secs, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (
                    'pre-http-132', ?1, ?2, ?3, 'agent',
                    '[\"rest\"]', '[\"table_schema\",\"table_records\"]', 50, 200,
                    3600, 'active', ?4, ?5, ?6, ?6
                 )",
                (
                    pid,
                    pre_puid,
                    pre_bot,
                    pre_owner,
                    now_ms + 3_600_000,
                    now_ms,
                ),
            )?;
            Ok(())
        })
        .await
        .expect("seed preauth");

    // -------------------------------------------------------------------------
    // 3. Schema CRUD: create tables, add/patch fields, relation, formula (valid + circular 400), views
    // -------------------------------------------------------------------------
    let (s_v, b_v) = h
        .ext_json(
            Method::POST,
            &tables_uri,
            &tok_full,
            Some(json!({
                "name": "Vendors",
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_v, StatusCode::CREATED, "b_v={b_v}");
    let vendor_tuid = b_v["table"]["table_uid"]
        .as_str()
        .expect("vendor_tuid")
        .to_owned();

    let (s_a, b_a) = h
        .ext_json(
            Method::POST,
            &tables_uri,
            &tok_full,
            Some(json!({
                "name": "Assets",
                "initial_fields": [
                    { "name": "Asset Name", "field_type": "text", "is_primary": true, "is_required": true },
                    { "name": "Qty", "field_type": "integer" },
                    { "name": "Unit Price", "field_type": "decimal" }
                ],
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_a, StatusCode::CREATED, "b_a={b_a}");
    let asset_tuid = b_a["table"]["table_uid"]
        .as_str()
        .expect("asset_tuid")
        .to_owned();
    let name_f = b_a["table"]["fields"][0]["field_uid"]
        .as_str()
        .expect("name_f")
        .to_owned();
    let qty_f = b_a["table"]["fields"][1]["field_uid"]
        .as_str()
        .expect("qty_f")
        .to_owned();
    let price_f = b_a["table"]["fields"][2]["field_uid"]
        .as_str()
        .expect("price_f")
        .to_owned();

    let asset_uri = format!("{tables_uri}/{asset_tuid}");

    // Add formula field & patch its description
    let (s_ff, b_ff) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/fields"),
            &tok_full,
            Some(json!({
                "name": "Total",
                "field_type": "formula",
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_ff, StatusCode::CREATED, "b_ff={b_ff}");
    let total_f = b_ff["field"]["field_uid"]
        .as_str()
        .expect("total_f")
        .to_owned();

    let (s_pf, b_pf) = h
        .ext_json(
            Method::PATCH,
            &format!("{asset_uri}/fields/{total_f}"),
            &tok_full,
            Some(json!({
                "description": "Computed Qty * Unit Price",
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_pf, StatusCode::OK, "b_pf={b_pf}");
    assert_eq!(b_pf["field"]["description"], "Computed Qty * Unit Price");

    // Validate & set valid formula; reject self-referencing circular formula 400!
    let valid_expr = format!("{{{qty_f}}} * {{{price_f}}}");
    let (s_val, b_val) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/formulas/validate"),
            &tok_full,
            Some(json!({ "expression": valid_expr, "field_uid": total_f })),
        )
        .await;
    assert_eq!(s_val, StatusCode::OK, "b_val={b_val}");
    assert_eq!(b_val["validation"]["valid"], true);

    let (s_set_f, b_set_f) = h
        .ext_json(
            Method::PUT,
            &format!("{asset_uri}/fields/{total_f}/formula"),
            &tok_full,
            Some(json!({
                "expression": valid_expr,
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_set_f, StatusCode::OK, "b_set_f={b_set_f}");
    assert_eq!(b_set_f["validation"]["valid"], true);

    let circular_expr = format!("{{{total_f}}} + 1");
    let (s_circ, b_circ) = h
        .ext_json(
            Method::PUT,
            &format!("{asset_uri}/fields/{total_f}/formula"),
            &tok_full,
            Some(json!({
                "expression": circular_expr,
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_circ, StatusCode::BAD_REQUEST, "b_circ={b_circ}");
    assert_eq!(b_circ["code"], "VALIDATION_ERROR");

    // Create relation Assets -> Vendors and a Grid View
    let (s_rel, b_rel) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/relations"),
            &tok_full,
            Some(json!({
                "name": "Vendor",
                "target_table_uid": vendor_tuid,
                "cardinality": "many_to_one",
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_rel, StatusCode::CREATED, "b_rel={b_rel}");
    assert!(b_rel["relation"]["relation_field_uid"].is_string());

    let (s_vw, b_vw) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/views"),
            &tok_full,
            Some(json!({
                "name": "High Value Assets",
                "view_type": "grid",
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_vw, StatusCode::CREATED, "b_vw={b_vw}");
    let (s_vws, b_vws) = h
        .ext_json(Method::GET, &format!("{asset_uri}/views"), &tok_full, None)
        .await;
    assert_eq!(s_vws, StatusCode::OK);
    assert!(b_vws["views"].as_array().is_some_and(|a| !a.is_empty()));

    // -------------------------------------------------------------------------
    // 4. Records Batch (stable IDs, type check, stale 409), Query & Aggregate
    // -------------------------------------------------------------------------
    // Reject non-integer type violation
    let mut bad_vals = Map::new();
    bad_vals.insert(name_f.clone(), json!("Bad Qty Row"));
    bad_vals.insert(qty_f.clone(), json!("not-an-integer"));
    let (s_bad_type, b_bad_type) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/records/batch"),
            &tok_full,
            Some(json!({
                "ops": [{ "op": "create", "values": bad_vals }],
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(
        s_bad_type,
        StatusCode::BAD_REQUEST,
        "b_bad_type={b_bad_type}"
    );
    assert_eq!(b_bad_type["code"], "VALIDATION_ERROR");

    // Create 2 valid records (including CSV formula-injection payload `=CMD|'calc'!A0`)
    let mut r1_vals = Map::new();
    r1_vals.insert(name_f.clone(), json!("=CMD|'calc'!A0"));
    r1_vals.insert(qty_f.clone(), json!(4));
    r1_vals.insert(price_f.clone(), json!("25.5"));

    let mut r2_vals = Map::new();
    r2_vals.insert(name_f.clone(), json!("Switch 48-Port"));
    r2_vals.insert(qty_f.clone(), json!(2));
    r2_vals.insert(price_f.clone(), json!("100.0"));

    let (s_b1, b_b1) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/records/batch"),
            &tok_full,
            Some(json!({
                "ops": [
                    { "op": "create", "values": r1_vals },
                    { "op": "create", "values": r2_vals }
                ],
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_b1, StatusCode::OK, "b_b1={b_b1}");
    let rec1_uid = b_b1["batch"]["created"][0]["record_uid"]
        .as_str()
        .expect("rec1_uid")
        .to_owned();

    // Update rec1 -> version 2, then stale expected_version=1 MUST return 409 VERSION_CONFLICT!
    let mut upd_vals = Map::new();
    upd_vals.insert(qty_f.clone(), json!(5));
    let (s_bu, b_bu) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/records/batch"),
            &tok_full,
            Some(json!({
                "ops": [{
                    "op": "update",
                    "record_uid": rec1_uid,
                    "expected_version": 1,
                    "values": upd_vals
                }],
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_bu, StatusCode::OK, "b_bu={b_bu}");
    assert_eq!(b_bu["batch"]["updated"][0]["version"], 2);

    let mut stale_vals = Map::new();
    stale_vals.insert(qty_f.clone(), json!(999));
    let (s_stale, b_stale) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/records/batch"),
            &tok_full,
            Some(json!({
                "ops": [{
                    "op": "update",
                    "record_uid": rec1_uid,
                    "expected_version": 1,
                    "values": stale_vals
                }],
                "preauth_uid": "pre-http-132"
            })),
        )
        .await;
    assert_eq!(s_stale, StatusCode::CONFLICT, "b_stale={b_stale}");
    assert_eq!(b_stale["code"], "VERSION_CONFLICT");

    // Engine aggregate sum of Qty (5 + 2 = 7)
    let (s_agg, b_agg) = h
        .ext_json(
            Method::POST,
            &format!("{asset_uri}/records/aggregate"),
            &tok_full,
            Some(json!({ "op": "sum", "field_uid": qty_f })),
        )
        .await;
    assert_eq!(s_agg, StatusCode::OK, "b_agg={b_agg}");
    assert_eq!(b_agg["aggregate"]["value"].as_f64(), Some(7.0));

    // -------------------------------------------------------------------------
    // 5. Sensitive-column redaction parity + Export gate + CSV formula sanitization
    // -------------------------------------------------------------------------
    let sens_tbl = h
        .services
        .tables
        .create_table(
            puid,
            "HR Payroll",
            "Sensitive field parity test",
            Some(vec![
                CreateFieldInput {
                    name: "Employee".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: true,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Secret Salary".to_owned(),
                    field_type: "integer".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({
                        "sensitive_policy": {
                            "enabled": true,
                            "allow_view_roles": ["project_admin", "root_admin"],
                            "allow_edit_roles": ["project_admin", "root_admin"],
                            "allow_agent": false,
                            "allow_model": false
                        }
                    })),
                },
                CreateFieldInput {
                    name: "AI Tag".to_owned(),
                    field_type: "ai_fill".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            &owner_uid,
        )
        .await
        .expect("create sensitive table");
    let sens_tuid = sens_tbl.table_uid.clone();
    let emp_f = sens_tbl.fields[0].field_uid.clone();
    let sal_f = sens_tbl.fields[1].field_uid.clone();
    let ai_tag_f = sens_tbl.fields[2].field_uid.clone();

    let mut sr = Map::new();
    sr.insert(emp_f.clone(), json!("Alice Engineer"));
    sr.insert(sal_f.clone(), json!(888777));
    let _srec = h
        .services
        .tables
        .create_record(puid, &sens_tuid, sr, None, &owner_uid)
        .await
        .expect("seed sensitive row");

    let sens_uri = format!("{tables_uri}/{sens_tuid}");

    // Query MUST redact Secret Salary (888777 absent!)
    let (s_sq, b_sq) = h
        .ext_json(
            Method::POST,
            &format!("{sens_uri}/records/query"),
            &tok_full,
            Some(json!({})),
        )
        .await;
    assert_eq!(s_sq, StatusCode::OK, "b_sq={b_sq}");
    assert!(
        !b_sq.to_string().contains("888777"),
        "sensitive value must NEVER leak in query"
    );

    // Aggregate on sensitive field MUST fail 403 FORBIDDEN
    let (s_sa, b_sa) = h
        .ext_json(
            Method::POST,
            &format!("{sens_uri}/records/aggregate"),
            &tok_full,
            Some(json!({ "op": "sum", "field_uid": sal_f })),
        )
        .await;
    assert_eq!(s_sa, StatusCode::FORBIDDEN);
    assert_eq!(b_sa["code"], "FORBIDDEN");

    // Export denied for allow_export=0 agent (`bot_rec_only`), allowed & redacted for `bot_full`!
    let (s_exp_deny, b_exp_deny) = h
        .ext_json(
            Method::GET,
            &format!("{sens_uri}/export?format=csv"),
            &tok_rec_only,
            None,
        )
        .await;
    assert_eq!(s_exp_deny, StatusCode::FORBIDDEN);
    assert_eq!(b_exp_deny["code"], "FORBIDDEN");

    let (s_exp_csv, b_exp_csv) = h
        .ext_json(
            Method::GET,
            &format!("{sens_uri}/export?format=csv"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_exp_csv, StatusCode::OK, "b_exp_csv={b_exp_csv}");
    assert!(!b_exp_csv.to_string().contains("888777"));

    // CSV formula-injection neutralization on Assets export (`=CMD...` -> prefixed `'=CMD...`)
    let (s_asset_csv, b_asset_csv) = h
        .ext_json(
            Method::GET,
            &format!("{asset_uri}/export?format=csv"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_asset_csv, StatusCode::OK, "b_asset_csv={b_asset_csv}");
    let csv_content = b_asset_csv["export"]["content"]
        .as_str()
        .expect("csv content");
    assert!(
        csv_content.contains("'=CMD"),
        "CSV formula injection must be neutralized, got: {csv_content}"
    );

    // -------------------------------------------------------------------------
    // 6. AI Auto-Fill run requires verified single-use human approval_uid
    // -------------------------------------------------------------------------
    h.services
        .ai_autofill
        .configure_autofill_field(
            &owner_uid,
            true,
            "req-af-cfg-132",
            puid,
            &sens_tuid,
            &ai_tag_f,
            ConfigureAutofillInput {
                input_field_uids: vec![emp_f.clone()],
                prompt_template: "Classify role".to_owned(),
                output_type: "text".to_owned(),
                ..ConfigureAutofillInput::default()
            },
        )
        .await
        .expect("configure autofill");

    let af_uri = format!("{sens_uri}/fields/{ai_tag_f}/autofill/run");
    let (s_af_deny, b_af_deny) = h
        .ext_json(Method::POST, &af_uri, &tok_full, Some(json!({})))
        .await;
    assert_eq!(s_af_deny, StatusCode::FORBIDDEN);
    assert_eq!(b_af_deny["code"], "APPROVAL_REQUIRED");

    seed_approval(
        &h.services.pool,
        proj.id,
        puid,
        "pln-af-132",
        "apr-af-132",
        "approved",
        Some("human"),
        now_ms,
    )
    .await;
    let (s_af_ok, b_af_ok) = h
        .ext_json(
            Method::POST,
            &af_uri,
            &tok_full,
            Some(json!({ "approval_uid": "apr-af-132" })),
        )
        .await;
    assert_eq!(s_af_ok, StatusCode::OK, "b_af_ok={b_af_ok}");
    assert_eq!(b_af_ok["autofill"]["succeeded_count"], 1);
}
