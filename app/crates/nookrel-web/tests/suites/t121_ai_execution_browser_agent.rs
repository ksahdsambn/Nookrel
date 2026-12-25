//! T121: AI Execution Runtime, Post-Write Readback Verification, Cancel,
//! Failed-Only Retry, Manual-Edit-Preserving Batch Restore & Unified Browser-Agent
//! Write Gate HTTP Integration Tests.
//!
//! Covers all PRD §10.4 / §12.1#3a / §12.2#3a / §05.3#1a/#1b / §14.2#20b scenarios:
//! 1. HTTP Browser-Agent provisioning (`POST /api/v1/agents` + `POST /api/v1/agents/{uid}/web-login`)
//!    and `browser_agent_write_gate` middleware blocking direct unapproved writes with
//!    `403 AGENT_APPROVAL_REQUIRED` + denied `agent.browser_write_denied` audit + zero writes.
//! 2. Browser Agent self-approval blocked (`403 AGENT_SELF_APPROVAL_FORBIDDEN`) and human
//!    rejection leaving target business records completely untouched.
//! 3. Unapproved plan run parks in `pending_confirmation` with zero business writes.
//! 4. 2-item batch execution (Task 1 + Doc 2) with edit-lease contention on Step 2 causing
//!    `partial_failed` -> idempotency replay returning the exact same `run_uid` -> lease release
//!    -> `POST .../retry` re-executing ONLY failed Step 2 (`attempt_count == 1` & version untouched
//!    on succeeded Step 1), verifying `readback_verified == true`.
//! 5. Activity attribution (`GET /api/v1/projects/{p}/activity`): Browser-Agent run attributed to
//!    canonical `agent_uid` with `actor_kind = "agent"` and `channel = "browser_agent"`; built-in AI
//!    run attributed to human initiator with `actor_kind = "human"` and `channel = "builtin_ai"`.
//! 6. Batch restore (`POST .../restore`) after subsequent manual edit to Task 1: reverts Doc 2 with
//!    incremented version (`restored`), preserves Task 1 manual edit intact (`restore_conflict`)
//!    and reports it in `recovery_report.conflicts`.
//! 7. Post-write readback verification mismatch (`inject_readback_mismatch_seq: 1`) marks step
//!    `failed` (`READBACK_VERIFICATION_FAILED`) and NEVER marks the run `succeeded`.
//! 8. Mid-run cancellation (`pause_after_step_seq: 1` -> `POST .../cancel`) transitions run to
//!    `canceled`, stops unstarted Step 2 (`canceled`), and keeps committed Step 1 intact.
//!
//! All assertions run end-to-end through the real Axum router with CSRF & session validation.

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
        dir.push(format!("nookrel-t121-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t121"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services"),
        );
        let state = WebState {
            services: Some(services.clone()),
            allow_test_fault_injection: true,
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
                request_id: "req-init-121".to_owned(),
                init_token: "init-secret-t121".to_owned(),
                team_name: "T121 Team".to_owned(),
                admin_username: "rootadmin121".to_owned(),
                admin_email: Some("root@t121.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin121", "RootPassword!123").await;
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
                "req-create-member-121",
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
        let (cookie, csrf, _) = self.login_with_body(identifier, password).await;
        (cookie, csrf)
    }

    async fn login_with_body(&self, identifier: &str, password: &str) -> (String, String, Value) {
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
        (set_cookie, csrf, parsed)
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

    async fn count_denied_audit(&self, action: &str) -> i64 {
        let act = action.to_owned();
        self.services
            .pool
            .read(move |conn| {
                let c: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM audit_logs WHERE action = ?1 AND outcome = 'denied'",
                    [act],
                    |r| r.get(0),
                )?;
                Ok(c)
            })
            .await
            .expect("count denied audit")
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn t121_ai_execution_and_browser_agent_write_gate() {
    let h = TestHarness::new("exec").await;

    let (root_cookie, root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (editor_a_cookie, editor_a_csrf, editor_a_id, editor_a_uid) = h
        .create_human_and_login(root_id, "editor_a121", "EditorAPass!123")
        .await;
    let (_editor_b_cookie, _editor_b_csrf, _editor_b_id, editor_b_uid) = h
        .create_human_and_login(root_id, "editor_b121", "EditorBPass!123")
        .await;

    // Create project & memberships.
    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-121",
            CreateProjectInput {
                name: "T121 Execution Project".to_owned(),
                description: "AI execution runtime & browser-Agent write gate".to_owned(),
                icon: "cpu".to_owned(),
                color: "#7c3aed".to_owned(),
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

    let ea_db = editor_a_uid.clone();
    let eb_db = editor_b_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, ea_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, eb_db),
            )?;
            Ok(())
        })
        .await
        .expect("add human editors");

    // Seed Task 1 & Doc 2 & Task 3 (for built-in AI / cancel / readback tests).
    let (st, t1_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tasks"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "title": "Task 1 Original" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={t1_res}");
    let task1_uid = t1_res["task_uid"].as_str().expect("task1_uid").to_owned();
    let task1_v1 = t1_res["version"].as_i64().expect("task1 version");

    let (st, t3_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tasks"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "title": "Task 3 Builtin Original" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={t3_res}");
    let task3_uid = t3_res["task_uid"].as_str().expect("task3_uid").to_owned();

    let doc2 = h
        .services
        .documents
        .create_document(
            &puid,
            editor_a_id,
            &editor_a_uid,
            "Doc 2 Original",
            Vec::new(),
            now_ms(),
        )
        .await
        .expect("create doc2");
    let doc2_uid = doc2.doc_uid.clone();

    // =========================================================================
    // 1. Provision Browser Agent over HTTP + Verify direct unapproved write gate
    // =========================================================================
    let (st, ag_created) = h
        .request_json(
            Method::POST,
            "/api/v1/agents",
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "display_name": "Browser Agent T121",
                "responsibility": "Task & doc drafting",
                "owner_user_uid": root_uid,
                "rest_enabled": false,
                "mcp_enabled": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={ag_created}");
    let agent_uid = ag_created["agent_uid"]
        .as_str()
        .expect("agent_uid")
        .to_owned();

    let (st, web_login_cfg) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/agents/{agent_uid}/web-login"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "enabled": true,
                "username": "browser_agt_121",
                "password": "AgentPassword!123"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={web_login_cfg}");
    assert_eq!(web_login_cfg["web_login_enabled"], true);
    assert_eq!(web_login_cfg["web_username"], "browser_agt_121");

    let (st, add_ag) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/members"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "subject_kind": "agent",
                "subject_uid": agent_uid,
                "role": "agent",
                "granted_actions": "read,edit_content"
            })),
        )
        .await;
    assert!(
        st == StatusCode::OK || st == StatusCode::CREATED,
        "status={st} body={add_ag}"
    );

    let (agent_cookie, agent_csrf, ag_login_json) = h
        .login_with_body("browser_agt_121", "AgentPassword!123")
        .await;
    assert_eq!(ag_login_json["user"]["account_kind"], "agent");

    // Seed an unauthorized project + doc + a sensitive column in the authorized project so we
    // verify positive Browser Agent visibility, zero unauthorized leak, and allow_agent=false!
    let unauth_proj = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-121-unauth",
            CreateProjectInput {
                name: "T121 Secret Unauth Project".to_owned(),
                description: "Unauthorized project for Browser Agent".to_owned(),
                icon: "lock".to_owned(),
                color: "#ef4444".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms(),
        )
        .await
        .expect("create unauthorized project");
    let unauth_puid = unauth_proj.project_uid.clone();
    let unauth_doc = h
        .services
        .documents
        .create_document(
            &unauth_puid,
            root_id,
            &root_uid,
            "T121_UNAUTH_CANARY_DOC",
            Vec::new(),
            now_ms(),
        )
        .await
        .expect("create unauthorized doc");
    let unauth_doc_uid = unauth_doc.doc_uid.clone();

    let (st, tbl_created) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tables"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({
                "name": "T121 Agent Sensitive Table",
                "fields": [
                    { "name": "PublicNote", "field_type": "text", "is_primary": true },
                    {
                        "name": "SecretPayroll",
                        "field_type": "text",
                        "config": {
                            "sensitive_policy": {
                                "enabled": true,
                                "classification": "confidential",
                                "allow_view_roles": ["project_admin", "editor"],
                                "allow_edit_roles": ["project_admin"],
                                "allow_export_roles": ["project_admin"],
                                "allow_outbound": false,
                                "allow_model": false,
                                "allow_agent": false
                            }
                        }
                    }
                ]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={tbl_created}");
    let sens_tbl_uid = tbl_created["table"]["table_uid"]
        .as_str()
        .expect("table_uid")
        .to_owned();
    let pub_fuid = tbl_created["table"]["fields"][0]["field_uid"]
        .as_str()
        .expect("pub_fuid")
        .to_owned();
    let sec_fuid = tbl_created["table"]["fields"][1]["field_uid"]
        .as_str()
        .expect("sec_fuid")
        .to_owned();
    let mut rec_vals = serde_json::Map::new();
    rec_vals.insert(pub_fuid, json!("T121_PUBLIC_VISIBLE_VALUE"));
    rec_vals.insert(sec_fuid, json!("T121_AGENT_FORBIDDEN_SECRET_999"));
    let (st, rec_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tables/{sens_tbl_uid}/records"),
            &root_cookie,
            Some(&root_csrf),
            Some(json!({ "values": Value::Object(rec_vals) })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={rec_res}");

    h.services
        .search_index
        .rebuild_all()
        .await
        .expect("rebuild search index");

    // (a) Browser Agent positive visibility on authorized project across /projects, 4 navs, /search, /docs/{id}/versions, /files
    let (st, ag_projs) = h
        .request_json(Method::GET, "/api/v1/projects", &agent_cookie, None, None)
        .await;
    assert_eq!(st, StatusCode::OK, "body={ag_projs}");
    let proj_uids: Vec<&str> = ag_projs["projects"]
        .as_array()
        .expect("projects array")
        .iter()
        .filter_map(|p| p["project_uid"].as_str())
        .collect();
    assert!(
        proj_uids.contains(&puid.as_str()),
        "Browser Agent must see authorized project {puid}, got {proj_uids:?}"
    );
    assert!(
        !proj_uids.contains(&unauth_puid.as_str()),
        "Browser Agent must NOT see unauthorized project {unauth_puid}, got {proj_uids:?}"
    );

    for nav_path in [
        "/api/v1/progress",
        "/api/v1/activity",
        "/api/v1/mine",
        "/api/v1/notifications",
    ] {
        let (st, nav_body) = h
            .request_json(Method::GET, nav_path, &agent_cookie, None, None)
            .await;
        assert_eq!(st, StatusCode::OK, "nav {nav_path} failed: {nav_body}");
        assert!(
            !nav_body.to_string().contains(&unauth_puid)
                && !nav_body.to_string().contains("T121_UNAUTH_CANARY_DOC"),
            "nav {nav_path} leaked unauthorized project: {nav_body}"
        );
    }

    let (st, ag_search_ok) = h
        .request_json(
            Method::GET,
            "/api/v1/search?q=Doc",
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={ag_search_ok}");
    assert!(
        ag_search_ok["total"].as_u64().unwrap_or(0) >= 1
            && ag_search_ok.to_string().contains(&doc2_uid),
        "Browser Agent must find authorized doc2 in /search: {ag_search_ok}"
    );

    // (b) Unauthorized project zero leak in /search and /docs/{id}/versions
    let (st, ag_search_unauth) = h
        .request_json(
            Method::GET,
            "/api/v1/search?q=T121_UNAUTH_CANARY_DOC",
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={ag_search_unauth}");
    assert_eq!(ag_search_unauth["total"], 0);
    assert_eq!(ag_search_unauth["hits"].as_array().map_or(0, Vec::len), 0);
    assert!(
        !ag_search_unauth["hits"]
            .to_string()
            .contains("T121_UNAUTH_CANARY_DOC")
    );

    let (st, doc2_vers) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/docs/{doc2_uid}/versions"),
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "authorized doc versions failed: {doc2_vers}"
    );

    let (st, unauth_vers) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/docs/{unauth_doc_uid}/versions"),
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert!(
        st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND,
        "unauthorized doc versions must be denied, got {st}: {unauth_vers}"
    );

    let (st, ag_files) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/files"),
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "authorized files list failed: {ag_files}"
    );

    // (c) sensitive_policy.allow_agent = false MUST still redact sensitive fields for Browser Agent!
    let (st, ag_recs) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/tables/{sens_tbl_uid}/records"),
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "authorized table records failed: {ag_recs}"
    );
    let ag_recs_str = ag_recs.to_string();
    assert!(
        ag_recs_str.contains("T121_PUBLIC_VISIBLE_VALUE"),
        "Browser Agent should read non-sensitive field: {ag_recs_str}"
    );
    assert!(
        !ag_recs_str.contains("T121_AGENT_FORBIDDEN_SECRET_999"),
        "Browser Agent MUST NOT read sensitive_policy.allow_agent=false column: {ag_recs_str}"
    );

    let (st, ag_chan_recs) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/tables/{sens_tbl_uid}/records/channel-view"),
            &agent_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "channel-view failed: {ag_chan_recs}");
    assert!(
        !ag_chan_recs
            .to_string()
            .contains("T121_AGENT_FORBIDDEN_SECRET_999"),
        "Browser Agent channel-view MUST NOT leak allow_agent=false column: {ag_chan_recs}"
    );

    // Direct unapproved task mutation by Browser Agent -> 403 AGENT_APPROVAL_REQUIRED + audit!
    let denied_before = h.count_denied_audit("agent.browser_write_denied").await;
    let (st, direct_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({ "title": "Bypassed Direct Edit", "expected_version": task1_v1 })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={direct_err}");
    assert_eq!(direct_err["code"], "AGENT_APPROVAL_REQUIRED");
    assert!(
        h.count_denied_audit("agent.browser_write_denied").await > denied_before,
        "direct unapproved browser-agent write must record denied audit"
    );

    // Forged X-Nookrel-Approval-Uid header is ALSO rejected!
    let (st, forged_err) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &agent_cookie,
            Some(&agent_csrf),
            &[("x-nookrel-approval-uid", "apr-forged-000000000000")],
            Some(json!({ "title": "Forged Header Edit", "expected_version": task1_v1 })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={forged_err}");
    assert_eq!(forged_err["code"], "AGENT_APPROVAL_REQUIRED");

    // Confirm Task 1 is 100% untouched.
    let (st, t1_check) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(t1_check["title"], "Task 1 Original");
    assert_eq!(t1_check["version"], task1_v1);

    // =========================================================================
    // 2. Agent Self-Approval Blocked + Human Rejection -> Zero Writes
    // =========================================================================
    let (st, rej_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({
                "title": "Agent Proposal To Reject",
                "channel": "browser_agent",
                "executor_uid": agent_uid,
                "items": [{
                    "item_key": "rej-t1",
                    "resource_kind": "task",
                    "resource_uid": task1_uid,
                    "action_kind": "update",
                    "before": { "title": "Task 1 Original" },
                    "after": { "title": "Rejected Title" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={rej_plan}");
    let rej_plan_uid = rej_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();

    // 3. Running unapproved plan parks in `pending_confirmation` with zero writes!
    let (st, pending_run) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({ "plan_uid": rej_plan_uid })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={pending_run}");
    assert_eq!(pending_run["run"]["status"], "pending_confirmation");

    let (st, rej_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{rej_plan_uid}/submit-for-approval"),
            &agent_cookie,
            Some(&agent_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let rej_apr_uid = rej_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, self_apr) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{rej_apr_uid}/approve"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={self_apr}");
    assert_eq!(self_apr["code"], "AGENT_SELF_APPROVAL_FORBIDDEN");

    let (st, human_rej) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{rej_apr_uid}/reject"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "reason": "not needed" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={human_rej}");
    assert_eq!(human_rej["approval"]["status"], "rejected");

    let (st, t1_after_rej) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(t1_after_rej["title"], "Task 1 Original");

    // =========================================================================
    // 4. 2-Item Batch Execution (Task 1 + Doc 2): Partial Failure on Item 2 +
    //    Idempotency Replay + Retry Failed-Only (Item 1 untouched!)
    // =========================================================================
    let (st, batch_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &agent_cookie,
            Some(&agent_csrf),
            Some(json!({
                "title": "Browser Agent 2-Item Batch",
                "channel": "browser_agent",
                "executor_uid": agent_uid,
                "items": [
                    {
                        "item_key": "step-task-1",
                        "resource_kind": "task",
                        "resource_uid": task1_uid,
                        "action_kind": "update",
                        "before": { "title": "Task 1 Original" },
                        "after": { "title": "Task 1 Agent Updated" }
                    },
                    {
                        "item_key": "step-doc-2",
                        "resource_kind": "doc",
                        "resource_uid": doc2_uid,
                        "action_kind": "update",
                        "before": { "title": "Doc 2 Original" },
                        "after": { "title": "Doc 2 Agent Updated" }
                    }
                ]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={batch_plan}");
    let batch_plan_uid = batch_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();

    let (st, batch_sub) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{batch_plan_uid}/submit-for-approval"
            ),
            &agent_cookie,
            Some(&agent_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let batch_apr_uid = batch_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, batch_apr_ok) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{batch_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({ "note": "human approved browser agent batch" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={batch_apr_ok}");

    // Lock Doc 2 with editor_b right before execution so Step 1 succeeds & Step 2 fails!
    let doc2_key = format!("doc:{doc2_uid}");
    let lease_b = h
        .services
        .edit_lock
        .acquire_lease(&doc2_key, &editor_b_uid, "human", 60_000, now_ms())
        .await
        .expect("lock doc2");

    let (st, run1_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            &[("idempotency-key", "idem-t121-batch-1")],
            Some(json!({
                "plan_uid": batch_plan_uid,
                "approval_uid": batch_apr_uid,
                "model_id": "gpt-4o-mini",
                "prompt_tokens": 180,
                "completion_tokens": 90
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={run1_res}");
    let run1 = &run1_res["run"];
    let run1_uid = run1["run_uid"].as_str().expect("run1_uid").to_owned();
    let run1_batch_uid = run1["batch_uid"].as_str().expect("batch_uid").to_owned();
    assert_eq!(run1["status"], "partial_failed");
    assert_eq!(run1["succeeded_steps"], 1);
    assert_eq!(run1["failed_steps"], 1);
    assert_eq!(run1["approver_uid"], editor_a_uid);
    assert_eq!(run1["total_tokens"], 270);
    assert_eq!(run1["steps"][0]["status"], "succeeded");
    assert_eq!(run1["steps"][0]["readback_verified"], true);
    assert_eq!(run1["steps"][0]["attempt_count"], 1);
    assert_eq!(run1["steps"][1]["status"], "failed");
    assert_eq!(run1["steps"][1]["error_code"], "RESOURCE_LOCKED");

    // Idempotency replay with same Idempotency-Key returns the EXACT same run_uid!
    let (st, replay_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            &[("idempotency-key", "idem-t121-batch-1")],
            Some(json!({
                "plan_uid": batch_plan_uid,
                "approval_uid": batch_apr_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={replay_res}");
    assert_eq!(replay_res["run"]["run_uid"], run1_uid);

    // Release Doc 2 lease -> Retry Failed Only -> Step 1 attempt_count STAYS 1, Step 2 succeeds!
    h.services
        .edit_lock
        .release_lease(&doc2_key, &lease_b.lease_token)
        .await
        .expect("release doc2 lease");

    let (st, retry_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs/{run1_uid}/retry"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={retry_res}");
    assert_eq!(retry_res["run"]["status"], "succeeded");
    assert_eq!(retry_res["run"]["steps"][0]["attempt_count"], 1);
    assert_eq!(
        retry_res["run"]["steps"][0]["applied_version"],
        task1_v1 + 1
    );
    assert_eq!(retry_res["run"]["steps"][1]["status"], "succeeded");
    assert_eq!(retry_res["run"]["steps"][1]["readback_verified"], true);
    assert_eq!(retry_res["run"]["steps"][1]["attempt_count"], 2);

    // Verify Task 1 & Doc 2 are actually persisted in business tables.
    let (st, t1_persisted) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(t1_persisted["title"], "Task 1 Agent Updated");
    assert_eq!(t1_persisted["version"], task1_v1 + 1);

    let (st, d2_persisted) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/docs/{doc2_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={d2_persisted}");
    assert_eq!(d2_persisted["document"]["title"], "Doc 2 Agent Updated");
    assert_eq!(d2_persisted["document"]["current_version"], 2);

    // =========================================================================
    // 5. Activity Attribution: Browser Agent independent identity vs Built-in AI
    //    human initiator (R05/5.3#1a/#1b, T046 follow-up)
    // =========================================================================
    let (st, builtin_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Built-in AI Single Task Update",
                "channel": "builtin_ai",
                "items": [{
                    "item_key": "builtin-t3",
                    "resource_kind": "task",
                    "resource_uid": task3_uid,
                    "action_kind": "update",
                    "before": { "title": "Task 3 Builtin Original" },
                    "after": { "title": "Task 3 Builtin Updated" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let builtin_plan_uid = builtin_plan["plan"]["plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, builtin_sub) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{puid}/ai/change-plans/{builtin_plan_uid}/submit-for-approval"
            ),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let builtin_apr_uid = builtin_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{builtin_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, builtin_run) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "plan_uid": builtin_plan_uid,
                "approval_uid": builtin_apr_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={builtin_run}");
    assert_eq!(builtin_run["run"]["status"], "succeeded");
    let builtin_batch_uid = builtin_run["run"]["batch_uid"].as_str().unwrap().to_owned();

    let (st, act_res) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/activity"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={act_res}");
    let activities = act_res["activities"].as_array().expect("activities");
    let has_agent_activity = activities.iter().any(|a| {
        a["batch_uid"] == run1_batch_uid
            && a["actor_uid"] == agent_uid
            && a["actor_kind"] == "agent"
            && a["channel"] == "browser_agent"
    });
    assert!(
        has_agent_activity,
        "expected browser_agent activity with canonical agent_uid={agent_uid}, got {act_res}"
    );
    let has_builtin_activity = activities.iter().any(|a| {
        a["batch_uid"] == builtin_batch_uid
            && a["actor_uid"] == editor_a_uid
            && a["actor_kind"] == "human"
            && a["channel"] == "builtin_ai"
    });
    assert!(
        has_builtin_activity,
        "expected builtin_ai activity attributed to human initiator={editor_a_uid}, got {act_res}"
    );

    // =========================================================================
    // 6. Batch Restore Protecting Subsequent Manual Edit (R12/12.2#3a)
    // =========================================================================
    let (st, manual_edit) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Task 1 Manual Human Edit",
                "expected_version": task1_v1 + 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={manual_edit}");

    let (st, restore_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs/{run1_uid}/restore"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={restore_res}");
    assert_eq!(restore_res["run"]["status"], "restored");
    assert_eq!(restore_res["run"]["steps"][0]["status"], "restore_conflict");
    assert_eq!(restore_res["run"]["steps"][1]["status"], "restored");
    let conflicts = restore_res["run"]["recovery_report"]["conflicts"]
        .as_array()
        .expect("restore conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["resource_uid"], task1_uid);

    // Task 1 manual edit MUST remain untouched; Doc 2 MUST revert cleanly to original title!
    let (st, t1_after_restore) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/tasks/{task1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(t1_after_restore["title"], "Task 1 Manual Human Edit");
    assert_eq!(t1_after_restore["version"], task1_v1 + 2);

    let (st, d2_after_restore) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/docs/{doc2_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={d2_after_restore}");
    assert_eq!(d2_after_restore["document"]["title"], "Doc 2 Original");
    assert_eq!(d2_after_restore["document"]["current_version"], 3);

    // =========================================================================
    // 7. Readback Verification Mismatch NEVER Marks Run `succeeded` (R10/10.4#2c)
    // =========================================================================
    let (st, rb_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Readback Mismatch Plan",
                "channel": "builtin_ai",
                "items": [{
                    "item_key": "rb-t3",
                    "resource_kind": "task",
                    "resource_uid": task3_uid,
                    "action_kind": "update",
                    "before": { "title": "Task 3 Builtin Updated" },
                    "after": { "title": "Task 3 Readback Fail" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let rb_plan_uid = rb_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let (st, rb_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{rb_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let rb_apr_uid = rb_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{rb_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, rb_run) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "plan_uid": rb_plan_uid,
                "approval_uid": rb_apr_uid,
                "inject_readback_mismatch_seq": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={rb_run}");
    assert_eq!(rb_run["run"]["status"], "failed");
    assert_eq!(rb_run["run"]["steps"][0]["status"], "failed");
    assert_eq!(rb_run["run"]["steps"][0]["readback_verified"], false);
    assert_eq!(
        rb_run["run"]["steps"][0]["error_code"],
        "READBACK_VERIFICATION_FAILED"
    );

    // =========================================================================
    // 8. Mid-Run Cancellation Stops Unstarted Steps & Preserves Committed (R10/10.4#2d)
    // =========================================================================
    let (st, cancel_plan) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "title": "Cancel Mid-Run Plan",
                "channel": "builtin_ai",
                "items": [
                    {
                        "item_key": "can-1",
                        "resource_kind": "task",
                        "action_kind": "create",
                        "before": {},
                        "after": { "title": "Committed Before Cancel" }
                    },
                    {
                        "item_key": "can-2",
                        "resource_kind": "task",
                        "action_kind": "create",
                        "before": {},
                        "after": { "title": "Never Executed After Cancel" }
                    }
                ]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let can_plan_uid = cancel_plan["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let (st, can_sub) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{can_plan_uid}/submit-for-approval"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let can_apr_uid = can_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{can_apr_uid}/approve"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, paused_run) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            Some(json!({
                "plan_uid": can_plan_uid,
                "approval_uid": can_apr_uid,
                "pause_after_step_seq": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={paused_run}");
    assert_eq!(paused_run["run"]["status"], "running");
    let can_run_uid = paused_run["run"]["run_uid"].as_str().unwrap().to_owned();

    let (st, canceled_run) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/runs/{can_run_uid}/cancel"),
            &editor_a_cookie,
            Some(&editor_a_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={canceled_run}");
    assert_eq!(canceled_run["run"]["status"], "canceled");
    assert_eq!(canceled_run["run"]["cancel_requested"], true);
    assert_eq!(canceled_run["run"]["steps"][0]["status"], "succeeded");
    assert_eq!(canceled_run["run"]["steps"][1]["status"], "canceled");

    // GET /ai/runs and GET /ai/runs/{run_uid} return full provenance.
    let (st, runs_list) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/runs?plan_uid={batch_plan_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={runs_list}");
    assert_eq!(runs_list["runs"].as_array().unwrap().len(), 1);
    assert_eq!(runs_list["runs"][0]["run_uid"], run1_uid);

    let (st, run_detail) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/runs/{run1_uid}"),
            &editor_a_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={run_detail}");
    assert_eq!(run_detail["run"]["status"], "restored");
}
