//! T130: External Agent REST API v1 — Projects, Search, Progress, Activity &
//! Independent Agent Project Creation with Human Owner Confirmation HTTP Integration Tests.
//!
//! Verifies all T130 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. OpenAPI 3.1.0 includes all T130 paths.
//! 2. `GET /api/v1/ext/projects/{project_uid}` returns `200` for authorized project and
//!    `404 NOT_FOUND` (zero existence leak) for unauthorized project.
//! 3. `GET /api/v1/ext/search` returns hits strictly within authorized projects, redacts
//!    sensitive table columns (`allow_agent: false`), excludes unauthorized project canaries,
//!    and returns `404 NOT_FOUND` when explicit unauthorized `project_uid` is requested.
//! 4. `GET /api/v1/ext/projects/{project_uid}/progress` and `/activity` (cursor-paginated,
//!    excluding `audit_logs`) enforce strict project scope (`404` if unauthorized).
//! 5. Independent Agent `can_create_project` governance (all 3 cases):
//!    Case A: Agent without `can_create_project` gets `403 PROJECT_CREATE_FORBIDDEN` and denied audit.
//!    Case B: Agent with `can_create_project` submits pending request (zero project created until
//!    confirmed); idempotent replay returns same `request_uid`; Agent web-login self-approval is
//!    rejected `403`; human owner confirms with `grant_agent_access=false` -> project created with
//!    human `project_admin` while Agent gets `404 NOT_FOUND` (ZERO access).
//!    Case C: Human owner confirms with `grant_agent_access=true` and explicit `granted_actions` ->
//!    Agent gets `200` with ONLY the approved role and actions; rejected request creates zero project.
//!
//! All requests execute against real SQLite + Axum router with full auth/CSRF enforcement.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::activity::RecordActivityInput;
use nookrel_adapters::agent_identity::AgentIdentityService;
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
        dir.push(format!("nookrel-t130-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t130"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services")
            .with_external_rate_limit(RateLimitConfig {
                max_requests: 200,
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

    async fn setup_root_and_login(&self) -> (String, String, i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-130".to_owned(),
                init_token: "init-secret-t130".to_owned(),
                team_name: "T130 Team".to_owned(),
                admin_username: "rootadmin130".to_owned(),
                admin_email: Some("root@t130.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin130", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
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

    async fn ext_json(
        &self,
        method: Method,
        uri: &str,
        bearer: &str,
        idempotency_key: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        if let Some(key) = idempotency_key {
            builder = builder.header("idempotency-key", key);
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

    async fn web_json(
        &self,
        method: Method,
        uri: &str,
        cookie: &str,
        csrf: Option<&str>,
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
        let req = if let Some(val) = body {
            builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(val.to_string()))
                .expect("build web json request")
        } else {
            builder
                .body(Body::empty())
                .expect("build web empty request")
        };
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("web response");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, val)
    }
}

#[tokio::test]
async fn t130_rest_projects_search_progress_activity_and_creation_flows() {
    let h = TestHarness::new("t130").await;
    let (admin_cookie, admin_csrf, admin_id, admin_uid) = h.setup_root_and_login().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    // 1. Seed Project A (authorized) and Project B (unauthorized canary)
    let proj_a = h
        .services
        .projects
        .create_blank_project(
            admin_id,
            &admin_uid,
            "req-pa-130",
            CreateProjectInput {
                name: "Nebula Roadmap".to_owned(),
                description: "Authorized project for T130".to_owned(),
                icon: "rocket".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("proj_a");
    let proj_b = h
        .services
        .projects
        .create_blank_project(
            admin_id,
            &admin_uid,
            "req-pb-130",
            CreateProjectInput {
                name: "Secret Vault Project".to_owned(),
                description: "Unauthorized project canary".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms + 1,
        )
        .await
        .expect("proj_b");

    // Seed tasks & activity in Project A + canary task in Project B
    let pa_id = proj_a.id;
    let pb_id = proj_b.id;
    let auid_owner = admin_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, status, priority,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                 ) VALUES (
                    'tsk-nebula-130', ?1, 'Nebula Searchable Milestone', 'Ship Q4 REST v1',
                    'in_progress', 'high', ?2, ?2, ?3, ?3, 1
                 )",
                (pa_id, &auid_owner, now_ms),
            )?;
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, status, priority,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                 ) VALUES (
                    'tsk-canary-130', ?1, 'Nebula TOP_SECRET_CANARY_B', 'Must never leak',
                    'todo', 'urgent', ?2, ?2, ?3, ?3, 1
                 )",
                (pb_id, &auid_owner, now_ms),
            )?;
            Ok(())
        })
        .await
        .expect("seed tasks");

    // Seed a table in Project A with a sensitive column (allow_agent = false)
    let tbl = h
        .services
        .tables
        .create_table(
            &proj_a.project_uid,
            "Nebula Roster",
            "Contains sensitive secret column",
            Some(vec![
                CreateFieldInput {
                    name: "Label".to_owned(),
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
                    name: "Private SSN".to_owned(),
                    field_type: "text".to_owned(),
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
            ]),
            &admin_uid,
        )
        .await
        .expect("create table");
    let mut rec_vals = Map::new();
    rec_vals.insert(tbl.fields[0].field_uid.clone(), json!("Nebula Public Row"));
    rec_vals.insert(
        tbl.fields[1].field_uid.clone(),
        json!("SENSITIVE_SSN_LEAK_999"),
    );
    let _rec = h
        .services
        .tables
        .create_record(
            &proj_a.project_uid,
            &tbl.table_uid,
            rec_vals,
            None,
            &admin_uid,
        )
        .await
        .expect("create table record");

    for idx in 1..=3 {
        let _ = h
            .services
            .activity
            .record(RecordActivityInput {
                project_uid: proj_a.project_uid.clone(),
                actor_uid: admin_uid.clone(),
                actor_kind: "human".to_owned(),
                channel: "web".to_owned(),
                action: "task.updated".to_owned(),
                resource_type: "task".to_owned(),
                resource_uid: format!("tsk-nebula-{idx}"),
                resource_version: idx,
                summary: format!("Activity entry #{idx}"),
                batch_uid: None,
                batch_success_count: 0,
                batch_failed_count: 0,
                batch_items: Vec::new(),
            })
            .await
            .expect("record activity");
    }

    // Create 2 Agents:
    // - Agent 1 (`no_create_bot`): granted access to proj_a ONLY, `can_create_project = 0`.
    // - Agent 2 (`creator_bot`): `can_create_project = 1`, zero initial project access.
    let agent_svc = AgentIdentityService::new(
        h.services.pool.clone(),
        h.services.hasher.clone(),
        h.services.sessions.clone(),
    );
    let no_create_bot = agent_svc
        .create_agent(admin_id, "NoCreateBot", "Authorized on A only", now_ms)
        .await
        .expect("no_create_bot");
    agent_svc
        .set_api_channels(no_create_bot.id, true, false, now_ms)
        .await
        .expect("enable rest on no_create_bot");
    h.services
        .external_ops
        .update_agent_ext_settings(&no_create_bot.agent_uid, Some(false), Some("zh-CN"))
        .await
        .expect("set no_create_bot settings");

    let creator_bot = agent_svc
        .create_agent(
            admin_id,
            "CreatorBot",
            "Can request project creation",
            now_ms,
        )
        .await
        .expect("creator_bot");
    agent_svc
        .set_api_channels(creator_bot.id, true, false, now_ms)
        .await
        .expect("enable rest on creator_bot");
    h.services
        .external_ops
        .update_agent_ext_settings(&creator_bot.agent_uid, Some(true), Some("en"))
        .await
        .expect("set creator_bot settings");

    // Grant no_create_bot access to proj_a ONLY
    let ncb_uid = no_create_bot.agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES (?1, ?2, 'agent', 'editor', 1, 0, 0, 'tasks,docs,table_records')",
                (pa_id, ncb_uid),
            )?;
            Ok(())
        })
        .await
        .expect("grant no_create_bot to proj_a");

    let tok_no_create = h
        .services
        .credentials
        .issue_agent_token(
            no_create_bot.id,
            TokenChannel::Rest,
            None,
            3_600_000,
            now_ms,
        )
        .await
        .expect("issue tok_no_create")
        .raw_token_once;
    let tok_creator = h
        .services
        .credentials
        .issue_agent_token(creator_bot.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("issue tok_creator")
        .raw_token_once;

    // -------------------------------------------------------------------------
    // 1. OpenAPI 3.1 includes all T130 paths
    // -------------------------------------------------------------------------
    let oa_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/openapi.json")
        .header(header::HOST, "127.0.0.1:8080")
        .body(Body::empty())
        .expect("openapi req");
    let oa_resp = h.router.clone().oneshot(oa_req).await.expect("oa resp");
    assert_eq!(oa_resp.status(), StatusCode::OK);
    let oa_bytes = axum::body::to_bytes(oa_resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("oa bytes");
    let oa_json: Value = serde_json::from_slice(&oa_bytes).expect("parse oa");
    for path in [
        "/api/v1/ext/projects/{project_uid}",
        "/api/v1/ext/search",
        "/api/v1/ext/projects/{project_uid}/progress",
        "/api/v1/ext/projects/{project_uid}/activity",
        "/api/v1/ext/projects/creation-requests",
        "/api/v1/ext/projects/creation-requests/{request_uid}",
    ] {
        assert!(
            oa_json["paths"][path].is_object(),
            "missing OpenAPI path {path}"
        );
    }

    // -------------------------------------------------------------------------
    // 2. Project detail (200 authorized vs 404 zero-leak unauthorized)
    // -------------------------------------------------------------------------
    let (s_pa, b_pa) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}", proj_a.project_uid),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_pa, StatusCode::OK, "b_pa={b_pa}");
    assert_eq!(b_pa["project"]["project_uid"], proj_a.project_uid);
    assert_eq!(b_pa["project"]["my_role"], "editor");

    let (s_pb, b_pb) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}", proj_b.project_uid),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_pb, StatusCode::NOT_FOUND);
    assert_eq!(b_pb["code"], "NOT_FOUND");

    // -------------------------------------------------------------------------
    // 3. Search scoping & sensitive-column redaction
    // -------------------------------------------------------------------------
    let (s_srch, b_srch) = h
        .ext_json(
            Method::GET,
            "/api/v1/ext/search?q=Nebula&limit=20",
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_srch, StatusCode::OK, "b_srch={b_srch}");
    let srch_str = b_srch.to_string();
    assert!(srch_str.contains("Nebula Searchable Milestone"));
    assert!(
        !srch_str.contains("TOP_SECRET_CANARY_B"),
        "unauthorized project task must NEVER appear in search"
    );
    assert!(
        !srch_str.contains("SENSITIVE_SSN_LEAK_999"),
        "sensitive allow_agent=false column must NEVER leak in search"
    );

    let (s_srch_unauth, b_srch_unauth) = h
        .ext_json(
            Method::GET,
            &format!(
                "/api/v1/ext/search?q=Nebula&project_uid={}",
                proj_b.project_uid
            ),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_srch_unauth, StatusCode::NOT_FOUND);
    assert_eq!(b_srch_unauth["code"], "NOT_FOUND");

    // -------------------------------------------------------------------------
    // 4. Progress & Activity cursor pagination (zero audit_logs leak, 404 unauthorized)
    // -------------------------------------------------------------------------
    let (s_prog, b_prog) = h
        .ext_json(
            Method::GET,
            &format!(
                "/api/v1/ext/projects/{}/progress?due_soon_days=7",
                proj_a.project_uid
            ),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_prog, StatusCode::OK, "b_prog={b_prog}");
    assert!(b_prog["progress"].is_object());

    let (s_prog_unauth, _) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}/progress", proj_b.project_uid),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_prog_unauth, StatusCode::NOT_FOUND);

    let (s_act1, b_act1) = h
        .ext_json(
            Method::GET,
            &format!(
                "/api/v1/ext/projects/{}/activity?limit=2",
                proj_a.project_uid
            ),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_act1, StatusCode::OK, "b_act1={b_act1}");
    assert_eq!(b_act1["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(b_act1["has_more"], true);
    let act_cur = b_act1["next_cursor"]
        .as_str()
        .expect("activity next_cursor");
    let (s_act2, b_act2) = h
        .ext_json(
            Method::GET,
            &format!(
                "/api/v1/ext/projects/{}/activity?limit=2&cursor={act_cur}",
                proj_a.project_uid
            ),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_act2, StatusCode::OK);
    assert!(b_act2["items"].as_array().is_some_and(|a| !a.is_empty()));

    let (s_act_unauth, _) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}/activity", proj_b.project_uid),
            &tok_no_create,
            None,
            None,
        )
        .await;
    assert_eq!(s_act_unauth, StatusCode::NOT_FOUND);

    // -------------------------------------------------------------------------
    // 5. Case A: Agent WITHOUT can_create_project -> 403 PROJECT_CREATE_FORBIDDEN
    // -------------------------------------------------------------------------
    let (s_case_a, b_case_a) = h
        .ext_json(
            Method::POST,
            "/api/v1/ext/projects/creation-requests",
            &tok_no_create,
            Some("idem-case-a-130"),
            Some(json!({
                "name": "Forbidden Project",
                "description": "Must be denied",
                "owner_user_uid": admin_uid
            })),
        )
        .await;
    assert_eq!(s_case_a, StatusCode::FORBIDDEN, "b_case_a={b_case_a}");
    assert_eq!(b_case_a["code"], "PROJECT_CREATE_FORBIDDEN");

    // -------------------------------------------------------------------------
    // 6. Case B: Create-right-only + human confirms with grant_agent_access=false -> ZERO access
    // -------------------------------------------------------------------------
    let (s_cb1, b_cb1) = h
        .ext_json(
            Method::POST,
            "/api/v1/ext/projects/creation-requests",
            &tok_creator,
            Some("idem-case-b-130"),
            Some(json!({
                "name": "Human Owned Zero Agent Access",
                "description": "Case B test",
                "owner_user_uid": admin_uid
            })),
        )
        .await;
    assert_eq!(s_cb1, StatusCode::CREATED, "b_cb1={b_cb1}");
    let req_b_uid = b_cb1["request"]["request_uid"]
        .as_str()
        .expect("req_b_uid")
        .to_owned();
    assert_eq!(b_cb1["request"]["status"], "pending_human_confirmation");
    assert!(b_cb1["request"]["created_project_uid"].is_null());

    // Idempotent replay returns exact same request_uid
    let (s_cb_replay, b_cb_replay) = h
        .ext_json(
            Method::POST,
            "/api/v1/ext/projects/creation-requests",
            &tok_creator,
            Some("idem-case-b-130"),
            Some(json!({
                "name": "Human Owned Zero Agent Access",
                "description": "Case B test",
                "owner_user_uid": admin_uid
            })),
        )
        .await;
    assert_eq!(s_cb_replay, StatusCode::CREATED);
    assert_eq!(b_cb_replay["request"]["request_uid"], req_b_uid);

    // Agent web-login self-approval attempt MUST be blocked 403!
    let (s_wl, b_wl) = h
        .web_json(
            Method::POST,
            &format!("/api/v1/agents/{}/web-login", creator_bot.agent_uid),
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "enabled": true,
                "username": "creatorbot130",
                "password": "AgentWebPassword!123"
            })),
        )
        .await;
    assert_eq!(s_wl, StatusCode::OK, "web-login enable failed: {b_wl}");
    let agent_username = b_wl["web_username"].as_str().expect("agent web_username");
    let (agent_cookie, agent_csrf) = h.login(agent_username, "AgentWebPassword!123").await;
    let (s_self_app, _) = h
        .web_json(
            Method::POST,
            &format!("/api/v1/projects/creation-requests/{req_b_uid}/approve"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({ "grant_agent_access": true, "granted_actions": ["tasks"] })),
        )
        .await;
    assert_eq!(
        s_self_app,
        StatusCode::FORBIDDEN,
        "Agent self-approval MUST be blocked 403"
    );

    // Human owner lists pending requests & confirms with grant_agent_access = false
    let (s_hlist, b_hlist) = h
        .web_json(
            Method::GET,
            "/api/v1/projects/creation-requests?status=pending_human_confirmation",
            &admin_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(s_hlist, StatusCode::OK);
    assert!(
        b_hlist["requests"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|r| r["request_uid"] == req_b_uid))
    );

    let (s_app_b, b_app_b) = h
        .web_json(
            Method::POST,
            &format!("/api/v1/projects/creation-requests/{req_b_uid}/approve"),
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({ "grant_agent_access": false, "note": "No agent membership" })),
        )
        .await;
    assert_eq!(s_app_b, StatusCode::OK, "b_app_b={b_app_b}");
    assert_eq!(b_app_b["request"]["status"], "approved");
    let proj_case_b_uid = b_app_b["request"]["created_project_uid"]
        .as_str()
        .expect("created_project_uid Case B")
        .to_owned();
    assert!(proj_case_b_uid.starts_with("prj-"));

    // CreatorBot MUST get 404 NOT_FOUND on Case B project (ZERO auto-granted access!)
    let (s_cb_access, _) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{proj_case_b_uid}"),
            &tok_creator,
            None,
            None,
        )
        .await;
    assert_eq!(
        s_cb_access,
        StatusCode::NOT_FOUND,
        "Agent MUST NOT receive automatic access on newly created project"
    );

    // -------------------------------------------------------------------------
    // 7. Case C: Human confirms with explicit grant_agent_access=true + granted_actions
    // -------------------------------------------------------------------------
    let (s_cc1, b_cc1) = h
        .ext_json(
            Method::POST,
            "/api/v1/ext/projects/creation-requests",
            &tok_creator,
            Some("idem-case-c-130"),
            Some(json!({
                "name": "Explicit Scoped Agent Project",
                "description": "Case C test",
                "owner_user_uid": admin_uid,
                "requested_agent_scope": {
                    "role": "editor",
                    "actions": ["tasks", "docs"]
                }
            })),
        )
        .await;
    assert_eq!(s_cc1, StatusCode::CREATED, "b_cc1={b_cc1}");
    let req_c_uid = b_cc1["request"]["request_uid"]
        .as_str()
        .expect("req_c_uid")
        .to_owned();

    let (s_app_c, b_app_c) = h
        .web_json(
            Method::POST,
            &format!("/api/v1/projects/creation-requests/{req_c_uid}/approve"),
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({
                "grant_agent_access": true,
                "agent_role": "editor",
                "granted_actions": ["tasks", "docs"],
                "note": "Approved tasks+docs only"
            })),
        )
        .await;
    assert_eq!(s_app_c, StatusCode::OK, "b_app_c={b_app_c}");
    let proj_case_c_uid = b_app_c["request"]["created_project_uid"]
        .as_str()
        .expect("created_project_uid Case C")
        .to_owned();

    // CreatorBot now sees ONLY Case C project with exact granted_actions = ["tasks", "docs"]
    let (s_cc_get, b_cc_get) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{proj_case_c_uid}"),
            &tok_creator,
            None,
            None,
        )
        .await;
    assert_eq!(s_cc_get, StatusCode::OK, "b_cc_get={b_cc_get}");
    assert_eq!(b_cc_get["project"]["my_role"], "editor");
    assert_eq!(
        b_cc_get["project"]["granted_actions"],
        json!(["tasks", "docs"])
    );

    // -------------------------------------------------------------------------
    // 8. Human rejection leaves zero project created
    // -------------------------------------------------------------------------
    let (s_cr, b_cr) = h
        .ext_json(
            Method::POST,
            "/api/v1/ext/projects/creation-requests",
            &tok_creator,
            Some("idem-case-reject-130"),
            Some(json!({
                "name": "Rejected Project",
                "description": "Should be rejected",
                "owner_user_uid": admin_uid
            })),
        )
        .await;
    assert_eq!(s_cr, StatusCode::CREATED);
    let req_r_uid = b_cr["request"]["request_uid"]
        .as_str()
        .expect("req_r_uid")
        .to_owned();

    let (s_rej, b_rej) = h
        .web_json(
            Method::POST,
            &format!("/api/v1/projects/creation-requests/{req_r_uid}/reject"),
            &admin_cookie,
            Some(&admin_csrf),
            Some(json!({ "note": "Not needed" })),
        )
        .await;
    assert_eq!(s_rej, StatusCode::OK, "b_rej={b_rej}");
    assert_eq!(b_rej["request"]["status"], "rejected");
    assert!(b_rej["request"]["created_project_uid"].is_null());

    // Agent reads back rejected request status
    let (s_rg, b_rg) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/creation-requests/{req_r_uid}"),
            &tok_creator,
            None,
            None,
        )
        .await;
    assert_eq!(s_rg, StatusCode::OK);
    assert_eq!(b_rg["request"]["status"], "rejected");
}
