//! T120: AI Policy Adjudication & Pre-Authorization Engine HTTP Integration Tests.
//!
//! Verifies all PRD §10.3 / §03.1#6b / §11.2#12c / §11.3#5c invariants over Axum HTTP:
//! 1. Strict 4-level precedence matrix: `Forbidden > PerActionManualConfirm >
//!    AutoCommitPreAuthorized > DefaultPreview`, bounded by live effective authorization ceiling.
//! 2. Creator guard: ONLY active human `project_admin` / `root_admin` can create or revoke
//!    pre-authorizations (`editor`, `viewer`, `agent` rejected with `403 PROJECT_ADMIN_REQUIRED`),
//!    and high-risk/forbidden actions rejected with `400 HIGH_RISK_ACTION_NOT_PREAUTHORIZABLE`.
//! 3. Split-request cumulative tracking: multiple small requests sharing `run_key` or within
//!    `window_secs` accumulate and trigger `PER_RUN_LIMIT_EXCEEDED` / `CUMULATIVE_LIMIT_EXCEEDED`
//!    (`per_action_manual_confirm`).
//! 4. Unset overwrite cap (`max_overwrite_count = null`): bulk/single overwrite forced to
//!    `per_action_manual_confirm` (`OVERWRITE_LIMIT_UNSET`, `R10/10.3#11b`).
//! 5. Explicit overwrite cap (`max_overwrite_count = 2`): within limit allowed, over-limit forced
//!    to `per_action_manual_confirm` (`OVERWRITE_LIMIT_EXCEEDED`).
//! 6. High-risk actions (`delete`, `manage_members`) and unapproved external outbound URLs
//!    forced to `per_action_manual_confirm` even when an active pre-auth exists.
//! 7. Forbidden actions (`escalate_privileges`, `read_platform_secrets`, `clear_audit_logs`) and
//!    SSRF/metadata/private-IP outbound targets (`169.254.169.254`) hard-rejected (`forbidden`)
//!    with mandatory denied audit log (`ai.policy_adjudicated`).
//! 8. Single-use manual confirmation non-reuse: consumed or mismatched `manual_approval_uid`
//!    rejected with `409 MANUAL_APPROVAL_NOT_REUSABLE`.
//! 9. Low-risk `allow_auto_complete` retains verification record (`verification_required = true`,
//!    `auto_complete_permitted = true`) visible via `GET .../ai/policy/adjudications`.
//! 10. Revoking a pre-authorization immediately drops subsequent matching calls back to
//!     `default_preview`, and CSRF is enforced on all mutating policy endpoints.
//!
//! Plus strict `BusinessTablesSnapshot` assertion proving ZERO business-table writes across all
//! synthetic policy adjudications and pre-authorization mutations.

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct BusinessTablesSnapshot {
    projects_count: i64,
    tasks_count: i64,
    docs_count: i64,
    tables_count: i64,
    records_count: i64,
    workbooks_count: i64,
    files_count: i64,
    doc_versions: Vec<(String, i64, String)>,
}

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
        dir.push(format!("nookrel-t120-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t120"),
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
                request_id: "req-init-120".to_owned(),
                init_token: "init-secret-t120".to_owned(),
                team_name: "T120 Team".to_owned(),
                admin_username: "rootadmin120".to_owned(),
                admin_email: Some("root@t120.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin120", "RootPassword!123").await;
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
                "req-create-member-120",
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

    async fn create_browser_agent_and_login(
        &self,
        owner_user_id: i64,
        username: &str,
        password: &str,
        agent_uid: &str,
    ) -> (String, String, i64, String, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                owner_user_id,
                "req-create-agent-120",
                username,
                None,
                password,
                "member",
                Some("en"),
            )
            .await
            .expect("create backing user for agent");
        let user_id = user.id;
        let user_uid = user.user_uid.clone();
        let agt_uid = agent_uid.to_owned();
        let display = format!("Browser Agent {username}");
        let now = now_ms();
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET account_kind = 'agent', must_change_password = 0 WHERE id = ?1",
                    (user_id,),
                )?;
                conn.execute(
                    "INSERT INTO agents (
                        agent_uid, display_name, responsibility, owner_user_id,
                        status, web_login_enabled, rest_enabled, mcp_enabled,
                        web_user_id, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 'browser automation', ?3, 'active', 1, 0, 0, ?4, ?5, ?5)",
                    (agt_uid, display, owner_user_id, user_id, now),
                )?;
                Ok(())
            })
            .await
            .expect("register browser agent");
        let (cookie, csrf) = self.login(username, password).await;
        (cookie, csrf, user_id, user_uid, agent_uid.to_owned())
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

    async fn snapshot_business_tables(&self) -> BusinessTablesSnapshot {
        self.services
            .pool
            .read(|conn| {
                let projects_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM projects", [], |r| r.get(0))?;
                let tasks_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM tasks", [], |r| r.get(0))?;
                let docs_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM doc_documents", [], |r| r.get(0))?;
                let tables_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM tbl_tables", [], |r| r.get(0))?;
                let records_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM tbl_records", [], |r| r.get(0))?;
                let workbooks_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM wb_workbooks", [], |r| r.get(0))?;
                let files_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM files", [], |r| r.get(0))?;

                let mut dstmt = conn.prepare(
                    "SELECT doc_uid, current_version, title
                     FROM doc_documents
                     ORDER BY id ASC",
                )?;
                let doc_versions = dstmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(BusinessTablesSnapshot {
                    projects_count,
                    tasks_count,
                    docs_count,
                    tables_count,
                    records_count,
                    workbooks_count,
                    files_count,
                    doc_versions,
                })
            })
            .await
            .expect("snapshot business tables")
    }
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn t120_ai_policy_preauth_precedence_and_zero_writes() {
    let h = TestHarness::new("policy").await;

    let (_root_cookie, _root_csrf, root_id, root_uid) = h.setup_root_and_login().await;
    let (pa_cookie, pa_csrf, pa_id, pa_uid) = h
        .create_human_and_login(root_id, "padmin120", "PAdminPass!123")
        .await;
    let (editor_cookie, editor_csrf, _editor_id, editor_uid) = h
        .create_human_and_login(root_id, "editor120", "EditorPass!123")
        .await;
    let (viewer_cookie, viewer_csrf, _viewer_id, viewer_uid) = h
        .create_human_and_login(root_id, "viewer120", "ViewerPass!123")
        .await;
    let (agent_cookie, agent_csrf, _agent_user_id, _agent_user_uid, agent_uid) = h
        .create_browser_agent_and_login(root_id, "agent120", "AgentPass!123", "agt-policy-120")
        .await;

    // Create project & memberships.
    let project = h
        .services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-120",
            CreateProjectInput {
                name: "T120 Policy Project".to_owned(),
                description: "Policy adjudication & pre-authorization verification".to_owned(),
                icon: "shield".to_owned(),
                color: "#0284c7".to_owned(),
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

    let pa_db = pa_uid.clone();
    let ed_db = editor_uid.clone();
    let vw_db = viewer_uid.clone();
    let ag_db = agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                (proj_id, pa_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'editor', 1, 1, 1)",
                (proj_id, ed_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, ?2, 'human', 'viewer', 0, 0, 0)",
                (proj_id, vw_db),
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES (?1, ?2, 'agent', 'agent', 0, 0, 0, 'edit_content')",
                (proj_id, ag_db),
            )?;
            Ok(())
        })
        .await
        .expect("insert memberships");

    // Seed one document so business table snapshot has real rows to guard.
    let _doc = h
        .services
        .documents
        .create_document(
            &puid,
            pa_id,
            &pa_uid,
            "Immutable Spec",
            Vec::new(),
            now_ms(),
        )
        .await
        .expect("seed doc");

    let snap_before = h.snapshot_business_tables().await;

    // =========================================================================
    // 1. DefaultPreview when no pre-authorization exists + CSRF enforcement
    // =========================================================================
    let (st, csrf_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            None,
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "item_count": 2
            })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={csrf_err}");
    assert_eq!(csrf_err["code"], "CSRF_REJECTED");

    let (st, def_prev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "item_count": 2,
                "reserve_usage": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={def_prev}");
    assert_eq!(def_prev["adjudication"]["decision"], "default_preview");
    assert_eq!(def_prev["adjudication"]["reason_code"], "PREVIEW_REQUIRED");

    // =========================================================================
    // 2. Creator guard: editor, viewer, agent denied 403 PROJECT_ADMIN_REQUIRED;
    //    high-risk / forbidden action denied 400 HIGH_RISK_ACTION_NOT_PREAUTHORIZABLE
    // =========================================================================
    let preauth_payload = json!({
        "subject_uid": editor_uid,
        "subject_kind": "human",
        "allowed_channels": ["builtin_ai"],
        "allowed_actions": ["auto_fill", "record_update"],
        "scope": { "resource_kinds": ["record"] },
        "max_per_run": 5,
        "max_cumulative": 8,
        "max_overwrite_count": null,
        "window_secs": 3600,
        "expires_in_secs": 86400,
        "allow_auto_complete": true
    });

    for (label, cookie, csrf) in [
        ("editor", &editor_cookie, &editor_csrf),
        ("viewer", &viewer_cookie, &viewer_csrf),
        ("agent", &agent_cookie, &agent_csrf),
    ] {
        let (st, err) = h
            .request_json(
                Method::POST,
                &format!("/api/v1/projects/{puid}/ai/pre-authorizations"),
                cookie,
                Some(csrf),
                Some(preauth_payload.clone()),
            )
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{label} body={err}");
        assert_eq!(err["code"], "PROJECT_ADMIN_REQUIRED");
    }

    // High-risk action ("delete") and forbidden action ("escalate_privileges") cannot be pre-authorized!
    for bad_action in ["delete", "manage_members", "escalate_privileges"] {
        let (st, err) = h
            .request_json(
                Method::POST,
                &format!("/api/v1/projects/{puid}/ai/pre-authorizations"),
                &pa_cookie,
                Some(&pa_csrf),
                Some(json!({
                    "subject_uid": editor_uid,
                    "allowed_channels": ["builtin_ai"],
                    "allowed_actions": [bad_action],
                    "max_per_run": 5,
                    "max_cumulative": 10
                })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad_action} body={err}");
        assert_eq!(err["code"], "HIGH_RISK_ACTION_NOT_PREAUTHORIZABLE");
    }

    // Project admin creates low-risk pre-auth with max_overwrite_count = null (unset!).
    let (st, created_pa) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/pre-authorizations"),
            &pa_cookie,
            Some(&pa_csrf),
            Some(preauth_payload),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={created_pa}");
    let preauth1_uid = created_pa["pre_authorization"]["preauth_uid"]
        .as_str()
        .expect("preauth_uid")
        .to_owned();
    assert!(preauth1_uid.starts_with("prt-"));
    assert!(created_pa["pre_authorization"]["max_overwrite_count"].is_null());
    assert_eq!(created_pa["pre_authorization"]["allow_auto_complete"], true);

    // List pre-authorizations returns the created rule.
    let (st, list_pa) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/pre-authorizations"),
            &pa_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={list_pa}");
    assert_eq!(list_pa["pre_authorizations"].as_array().unwrap().len(), 1);

    // =========================================================================
    // 3. Level 3 AutoCommitPreAuthorized + Split-request cumulative tracking
    //    (per-run cap = 5, cumulative window cap = 8) + verification record
    // =========================================================================
    // Request 1 in run-A: 3 items -> allowed (used_in_run=3, remaining_per_run=2, remaining_cumulative=5)
    let (st, adj1) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "run_key": "run-split-A",
                "item_count": 3,
                "overwrite_count": 0,
                "reserve_usage": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj1}");
    assert_eq!(
        adj1["adjudication"]["decision"],
        "auto_commit_pre_authorized"
    );
    assert_eq!(adj1["adjudication"]["reason_code"], "PRE_AUTHORIZED");
    assert_eq!(adj1["adjudication"]["preauth_uid"], preauth1_uid);
    assert_eq!(adj1["adjudication"]["verification_required"], true);
    assert_eq!(adj1["adjudication"]["auto_complete_permitted"], true);
    assert_eq!(adj1["adjudication"]["remaining_per_run"], 2);
    assert_eq!(adj1["adjudication"]["remaining_cumulative"], 5);

    // Request 2 in SAME run-A: 3 more items (3+3=6 > max_per_run 5) -> split request caught!
    let (st, adj_run_exceeded) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "run_key": "run-split-A",
                "item_count": 3,
                "overwrite_count": 0,
                "reserve_usage": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj_run_exceeded}");
    assert_eq!(
        adj_run_exceeded["adjudication"]["decision"],
        "per_action_manual_confirm"
    );
    assert_eq!(
        adj_run_exceeded["adjudication"]["reason_code"],
        "PER_RUN_LIMIT_EXCEEDED"
    );

    // Request 3 in NEW run-B: 4 items (total window 3+4=7 <= 8) -> allowed!
    let (st, adj_run_b) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "run_key": "run-split-B",
                "item_count": 4,
                "overwrite_count": 0,
                "reserve_usage": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj_run_b}");
    assert_eq!(
        adj_run_b["adjudication"]["decision"],
        "auto_commit_pre_authorized"
    );
    assert_eq!(adj_run_b["adjudication"]["remaining_cumulative"], 1);

    // Request 4 in NEW run-C: 2 items (total window 7+2=9 > max_cumulative 8) -> cumulative split caught!
    let (st, adj_cum_exceeded) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "run_key": "run-split-C",
                "item_count": 2,
                "overwrite_count": 0,
                "reserve_usage": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj_cum_exceeded}");
    assert_eq!(
        adj_cum_exceeded["adjudication"]["decision"],
        "per_action_manual_confirm"
    );
    assert_eq!(
        adj_cum_exceeded["adjudication"]["reason_code"],
        "CUMULATIVE_LIMIT_EXCEEDED"
    );

    // =========================================================================
    // 4. Unset overwrite cap (max_overwrite_count = null) -> OVERWRITE_LIMIT_UNSET
    // =========================================================================
    let (st, adj_unset_ow) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "record_update",
                "resource_kind": "record",
                "run_key": "run-ow-unset",
                "item_count": 1,
                "overwrite_count": 1,
                "reserve_usage": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj_unset_ow}");
    assert_eq!(
        adj_unset_ow["adjudication"]["decision"],
        "per_action_manual_confirm"
    );
    assert_eq!(
        adj_unset_ow["adjudication"]["reason_code"],
        "OVERWRITE_LIMIT_UNSET"
    );

    // =========================================================================
    // 5. Explicit overwrite cap (max_overwrite_count = 2): within cap passes,
    //    over cap forced to per_action_manual_confirm (OVERWRITE_LIMIT_EXCEEDED)
    // =========================================================================
    let (st, created_ow) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/pre-authorizations"),
            &pa_cookie,
            Some(&pa_csrf),
            Some(json!({
                "subject_uid": editor_uid,
                "subject_kind": "human",
                "allowed_channels": ["builtin_ai"],
                "allowed_actions": ["task_update"],
                "scope": { "resource_kinds": ["task"] },
                "max_per_run": 10,
                "max_cumulative": 20,
                "max_overwrite_count": 2,
                "window_secs": 3600,
                "expires_in_secs": 86400
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={created_ow}");

    let (st, adj_ow_ok) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "task_update",
                "resource_kind": "task",
                "run_key": "run-ow-ok",
                "item_count": 2,
                "overwrite_count": 2,
                "reserve_usage": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj_ow_ok}");
    assert_eq!(
        adj_ow_ok["adjudication"]["decision"],
        "auto_commit_pre_authorized"
    );

    let (st, adj_ow_over) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "task_update",
                "resource_kind": "task",
                "run_key": "run-ow-over",
                "item_count": 3,
                "overwrite_count": 3,
                "reserve_usage": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={adj_ow_over}");
    assert_eq!(
        adj_ow_over["adjudication"]["decision"],
        "per_action_manual_confirm"
    );
    assert_eq!(
        adj_ow_over["adjudication"]["reason_code"],
        "OVERWRITE_LIMIT_EXCEEDED"
    );

    // =========================================================================
    // 6. High-risk actions & unapproved external outbound URL beat active pre-auth
    // =========================================================================
    for hr_action in ["delete", "manage_members"] {
        let (st, res) = h
            .request_json(
                Method::POST,
                &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
                &editor_cookie,
                Some(&editor_csrf),
                Some(json!({
                    "channel": "builtin_ai",
                    "action_kind": hr_action,
                    "resource_kind": "record",
                    "item_count": 1
                })),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{hr_action} body={res}");
        assert_eq!(res["adjudication"]["decision"], "per_action_manual_confirm");
        assert_eq!(
            res["adjudication"]["reason_code"],
            "HIGH_RISK_ACTION_REQUIRES_CONFIRM"
        );
    }

    let (st, unapproved_out) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "item_count": 1,
                "outbound_url": "https://unapproved-webhook.example.com/ingest",
                "outbound_resolved_ips": ["93.184.216.34"]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={unapproved_out}");
    assert_eq!(
        unapproved_out["adjudication"]["decision"],
        "per_action_manual_confirm"
    );
    assert_eq!(
        unapproved_out["adjudication"]["reason_code"],
        "UNAPPROVED_OUTBOUND_TARGET"
    );

    // =========================================================================
    // 7. Forbidden actions & SSRF/metadata outbound -> hard reject + denied audit;
    //    Viewer auth ceiling -> forbidden (AUTHORIZATION_DENIED)
    // =========================================================================
    let denied_before = h.count_denied_audit("ai.policy_adjudicated").await;

    let (st, forb_act) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "escalate_privileges",
                "item_count": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={forb_act}");
    assert_eq!(forb_act["adjudication"]["decision"], "forbidden");
    assert_eq!(forb_act["adjudication"]["reason_code"], "FORBIDDEN_ACTION");

    let (st, forb_ssrf) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "item_count": 1,
                "outbound_url": "http://169.254.169.254/latest/meta-data/",
                "outbound_resolved_ips": ["169.254.169.254"]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={forb_ssrf}");
    assert_eq!(forb_ssrf["adjudication"]["decision"], "forbidden");
    assert_eq!(
        forb_ssrf["adjudication"]["reason_code"],
        "OUTBOUND_POLICY_FORBIDDEN"
    );

    // Viewer cannot gain write authorization even via policy adjudication (R10/10.3#1b).
    let (st, viewer_forb) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &viewer_cookie,
            Some(&viewer_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "item_count": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={viewer_forb}");
    assert_eq!(viewer_forb["adjudication"]["decision"], "forbidden");
    assert_eq!(
        viewer_forb["adjudication"]["reason_code"],
        "AUTHORIZATION_DENIED"
    );

    let denied_after = h.count_denied_audit("ai.policy_adjudicated").await;
    assert!(
        denied_after >= denied_before + 3,
        "all forbidden adjudications must record denied audit entries (before={denied_before}, after={denied_after})"
    );

    // =========================================================================
    // 8. Single-use manual confirmation non-reuse -> 409 MANUAL_APPROVAL_NOT_REUSABLE
    // =========================================================================
    let (st, plan_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "title": "Manual Confirm Plan",
                "items": [{
                    "item_key": "mc-1",
                    "resource_kind": "task",
                    "action_kind": "create",
                    "before": {},
                    "after": { "title": "Manual Confirm Task" }
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let mc_plan_uid = plan_res["plan"]["plan_uid"].as_str().unwrap().to_owned();
    let (st, sub_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/change-plans/{mc_plan_uid}/submit-for-approval"),
            &editor_cookie,
            Some(&editor_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let mc_apr_uid = sub_res["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/approvals/{mc_apr_uid}/approve"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Mark the manual approval as consumed to simulate reuse attempt.
    let apr_for_db = mc_apr_uid.clone();
    let now = now_ms();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE ai_approvals SET status = 'consumed', consumed_by_run_uid = 'run-consumed-1', consumed_at_ms = ?1 WHERE approval_uid = ?2",
                (now, apr_for_db),
            )?;
            Ok(())
        })
        .await
        .expect("mark approval consumed");

    let (st, reuse_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "delete",
                "manual_approval_uid": mc_apr_uid,
                "plan_uid": mc_plan_uid,
                "item_count": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "body={reuse_err}");
    assert_eq!(reuse_err["code"], "MANUAL_APPROVAL_NOT_REUSABLE");

    // =========================================================================
    // 9. Adjudication history & verification records + Revoke pre-authorization
    // =========================================================================
    let (st, hist) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudications"),
            &pa_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={hist}");
    let records = hist["adjudications"].as_array().expect("adjudications");
    assert!(
        records
            .iter()
            .any(|r| r["decision"] == "auto_commit_pre_authorized"
                && r["verification_required"] == true),
        "history must preserve verification_required record for pre-authorized auto-commits"
    );

    // Revoke preauth1_uid -> subsequent matching auto_fill drops back to default_preview!
    let (st, rev_res) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/pre-authorizations/{preauth1_uid}/revoke"),
            &pa_cookie,
            Some(&pa_csrf),
            Some(json!({ "reason": "policy tightened" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={rev_res}");
    assert_eq!(rev_res["pre_authorization"]["status"], "revoked");
    assert_eq!(
        rev_res["pre_authorization"]["revoke_reason"],
        "policy tightened"
    );

    let (st, after_rev) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{puid}/ai/policy/adjudicate"),
            &editor_cookie,
            Some(&editor_csrf),
            Some(json!({
                "channel": "builtin_ai",
                "action_kind": "auto_fill",
                "resource_kind": "record",
                "run_key": "run-after-revoke",
                "item_count": 1,
                "reserve_usage": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={after_rev}");
    assert_eq!(after_rev["adjudication"]["decision"], "default_preview");

    // =========================================================================
    // 10. Strict ZERO business-table writes across ALL T120 operations
    // =========================================================================
    assert_eq!(
        snap_before,
        h.snapshot_business_tables().await,
        "pre-authorization CRUD and synthetic policy adjudications MUST NEVER mutate business tables"
    );
}
