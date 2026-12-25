//! T122: Built-in AI Project Planning, Template & Module Drafts, Task Breakdown,
//! Assignee Authorization Verification, Idempotent Duplicate-Project Protection,
//! and Document/Session-to-Task Extraction HTTP Integration Tests.
//!
//! Verifies all PRD §03.2#12d / §04.1#1a / §04.2#11b/#11c / §06#8a / §10.2#2b / §10.3#5a / §15.2#2a
//! invariants over Axum HTTP:
//! 1. Member without `can_create_project` blocked with `403 PROJECT_CREATE_FORBIDDEN` (+ CSRF check).
//! 2. NL project planning preview produces project/modules/lists/tasks/auth_scope with ZERO business
//!    writes, and supports per-item partial cancellation (`PATCH .../items`).
//! 3. Unauthorized / out-of-project assignee rejected with `403 UNAUTHORIZED_ASSIGNEE` and ZERO
//!    projects/lists/tasks created.
//! 4. Simulated mid-commit partial failure (`simulate_fail_task_key`) + idempotent retry with the
//!    same `Idempotency-Key` completes remaining tasks with ZERO duplicate projects, lists, or tasks,
//!    makes the initiator `project_admin`, and creates only non-canceled items; subsequent replay
//!    returns the same `project_uid` with zero duplicates.
//! 5. Document/meeting-minutes-to-tasks (`POST .../ai/docs/{doc_uid}/to-tasks/preview`) preserves
//!    `doc_uid`/`block_uid`/`version` source refs and writes back `doc_links` upon approved execution.
//! 6. Conversation/session-to-tasks (`POST .../ai/sessions/{session_uid}/to-tasks/preview`) enforces
//!    private session ownership and preserves `session_uid`/`message_uid` source refs with zero
//!    writes during preview.
//!
//! All requests execute end-to-end through `build_router_with_state` with session & CSRF validation.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::DocBlockInput;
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
        dir.push(format!("nookrel-t122-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t122"),
                false,
                Some("http://127.0.0.1:8080".to_owned()),
                None,
            )
            .await
            .expect("init app services"),
        );
        let state = WebState {
            services: Some(services.clone()),
            ..WebState::default().with_test_fault_injection(true)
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
                request_id: "req-init-122".to_owned(),
                init_token: "init-secret-t122".to_owned(),
                team_name: "T122 Team".to_owned(),
                admin_username: "rootadmin122".to_owned(),
                admin_email: Some("root@t122.local".to_owned()),
                admin_password: "RootPassword!123".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .expect("bootstrap root admin");
        let (cookie, csrf) = self.login("rootadmin122", "RootPassword!123").await;
        (cookie, csrf, init.admin_user.id, init.admin_user.user_uid)
    }

    async fn create_human_and_login(
        &self,
        admin_user_id: i64,
        username: &str,
        password: &str,
        can_create_project: bool,
    ) -> (String, String, i64, String) {
        let user = self
            .services
            .onboarding
            .admin_create_user(
                admin_user_id,
                "req-create-member-122",
                username,
                None,
                password,
                "member",
                Some("zh-CN"),
            )
            .await
            .expect("create human member");
        let uid_for_db = user.user_uid.clone();
        let user_id = user.id;
        let can_create_int: i64 = if can_create_project { 1 } else { 0 };
        self.services
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET must_change_password = 0 WHERE user_uid = ?1",
                    (uid_for_db,),
                )?;
                conn.execute(
                    "UPDATE team_memberships SET can_create_project = ?1 WHERE user_id = ?2",
                    (can_create_int, user_id),
                )?;
                Ok(())
            })
            .await
            .expect("configure member flags");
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
async fn t122_ai_project_planning_and_task_extraction_e2e() {
    let h = TestHarness::new("plan").await;

    let (_root_cookie, _root_csrf, root_id, _root_uid) = h.setup_root_and_login().await;
    let (nocreate_cookie, nocreate_csrf, _nc_id, _nc_uid) = h
        .create_human_and_login(root_id, "nocreate122", "NoCreatePass!123", false)
        .await;
    let (planner_cookie, planner_csrf, planner_id, planner_uid) = h
        .create_human_and_login(root_id, "planner122", "PlannerPass!123", true)
        .await;
    let (teammate_cookie, teammate_csrf, _tm_id, teammate_uid) = h
        .create_human_and_login(root_id, "teammate122", "TeammatePass!123", false)
        .await;
    let (_outsider_cookie, _outsider_csrf, _out_id, outsider_uid) = h
        .create_human_and_login(root_id, "outsider122", "OutsiderPass!123", false)
        .await;

    // =========================================================================
    // 1. Member without can_create_project blocked 403 PROJECT_CREATE_FORBIDDEN
    // =========================================================================
    let (st, csrf_err) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/project-plans/preview",
            &planner_cookie,
            None,
            Some(json!({ "prompt": "Missing CSRF project" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(csrf_err["code"], "CSRF_REJECTED");

    let (st, forbidden_res) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/project-plans/preview",
            &nocreate_cookie,
            Some(&nocreate_csrf),
            Some(json!({ "prompt": "Create unauthorized delivery project" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={forbidden_res}");
    assert_eq!(forbidden_res["code"], "PROJECT_CREATE_FORBIDDEN");
    assert_eq!(h.count_table("projects").await, 0);

    // =========================================================================
    // 2. Unauthorized assignee rejected (403 UNAUTHORIZED_ASSIGNEE, zero writes)
    // =========================================================================
    let (st, bad_assignee_plan) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/project-plans/preview",
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({
                "prompt": "Launch plan with unauthorized outsider",
                "project_name": "Bad Assignee Project",
                "member_uids": [teammate_uid],
                "lists": [{ "item_key": "lst-1", "name": "Backlog" }],
                "tasks": [{
                    "item_key": "tsk-bad",
                    "list_key": "lst-1",
                    "title": "Assigned to outsider",
                    "assignee_uid": outsider_uid
                }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={bad_assignee_plan}");
    let bad_pp_uid = bad_assignee_plan["project_plan"]["project_plan_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(h.count_table("projects").await, 0);

    let (st, bad_commit) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/ai/project-plans/{bad_pp_uid}/commit"),
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={bad_commit}");
    assert_eq!(bad_commit["code"], "UNAUTHORIZED_ASSIGNEE");
    assert_eq!(h.count_table("projects").await, 0);
    assert_eq!(h.count_table("tasks").await, 0);

    // =========================================================================
    // 3. NL Project Preview (0 writes) -> Partial Cancel -> Simulated Partial
    //    Failure -> Idempotent Retry (0 duplicates, initiator = project_admin)
    // =========================================================================
    let (st, preview_res) = h
        .request_json_headers(
            Method::POST,
            "/api/v1/ai/project-plans/preview",
            &planner_cookie,
            Some(&planner_csrf),
            &[("idempotency-key", "idem-t122-proj-1")],
            Some(json!({
                "prompt": "Plan Q4 customer launch with intake, delivery, and QA tasks",
                "project_name": "Q4 Customer Launch",
                "template_key": "software_delivery",
                "timezone": "UTC",
                "member_uids": [teammate_uid],
                "lists": [
                    { "item_key": "lst-plan", "name": "Planning" },
                    { "item_key": "lst-exec", "name": "Execution" }
                ],
                "tasks": [
                    {
                        "item_key": "tsk-1",
                        "list_key": "lst-plan",
                        "title": "Finalize Scope",
                        "priority": "high",
                        "assignee_uid": planner_uid
                    },
                    {
                        "item_key": "tsk-2",
                        "list_key": "lst-exec",
                        "title": "Build Release Artifact",
                        "priority": "high",
                        "assignee_uid": teammate_uid
                    },
                    {
                        "item_key": "tsk-3",
                        "list_key": "lst-exec",
                        "title": "Optional Promo Banner",
                        "priority": "low"
                    }
                ]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={preview_res}");
    let pp = &preview_res["project_plan"];
    let pp_uid = pp["project_plan_uid"].as_str().unwrap().to_owned();
    assert_eq!(pp["status"], "preview");
    assert_eq!(pp["auth_scope"]["initiator_uid"], planner_uid);
    assert_eq!(pp["auth_scope"]["initiator_role"], "project_admin");
    assert_eq!(pp["auth_scope"]["can_create_project"], true);
    assert_eq!(h.count_table("projects").await, 0);
    assert_eq!(h.count_table("tasks").await, 0);

    // Cancel optional task tsk-3 before committing!
    let (st, patched) = h
        .request_json(
            Method::PATCH,
            &format!("/api/v1/ai/project-plans/{pp_uid}/items"),
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({
                "toggles": [{ "item_key": "tsk-3", "selected": false }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={patched}");
    assert_eq!(patched["project_plan"]["canceled_items_count"], 1);
    assert_eq!(patched["project_plan"]["valid_for_commit"], true);

    // Commit 1: simulate failure on tsk-2 -> partial_failed (project + lists + tsk-1 created).
    let (st, partial_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/ai/project-plans/{pp_uid}/commit"),
            &planner_cookie,
            Some(&planner_csrf),
            &[("idempotency-key", "idem-t122-proj-1")],
            Some(json!({
                "confirmed": true,
                "simulate_fail_task_key": "tsk-2"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={partial_res}");
    assert_eq!(partial_res["project_plan"]["status"], "partial_failed");
    let created_puid = partial_res["project_uid"]
        .as_str()
        .expect("project_uid")
        .to_owned();
    assert_eq!(h.count_table("projects").await, 1);
    assert_eq!(h.count_table("task_lists").await, 2);
    assert_eq!(h.count_table("tasks").await, 1);

    // Commit 2 (idempotent retry): creates ONLY tsk-2 with ZERO duplicate projects/lists/tasks!
    let (st, retry_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/ai/project-plans/{pp_uid}/commit"),
            &planner_cookie,
            Some(&planner_csrf),
            &[("idempotency-key", "idem-t122-proj-1")],
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={retry_res}");
    assert_eq!(retry_res["project_plan"]["status"], "committed");
    assert_eq!(retry_res["project_uid"], created_puid);
    assert_eq!(h.count_table("projects").await, 1);
    assert_eq!(h.count_table("task_lists").await, 2);
    assert_eq!(h.count_table("tasks").await, 2);

    // Commit 3 (duplicate replay): still exact same project_uid & zero duplicates!
    let (st, replay_res) = h
        .request_json_headers(
            Method::POST,
            &format!("/api/v1/ai/project-plans/{pp_uid}/commit"),
            &planner_cookie,
            Some(&planner_csrf),
            &[("idempotency-key", "idem-t122-proj-1")],
            Some(json!({ "confirmed": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={replay_res}");
    assert_eq!(replay_res["project_uid"], created_puid);
    assert_eq!(h.count_table("projects").await, 1);
    assert_eq!(h.count_table("tasks").await, 2);

    // Verify GET project-plan detail + initiator is project_admin + canceled task absent.
    let (st, pp_get) = h
        .request_json(
            Method::GET,
            &format!("/api/v1/ai/project-plans/{pp_uid}"),
            &planner_cookie,
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pp_get["project_plan"]["status"], "committed");

    let puid_db = created_puid.clone();
    let planner_db = planner_uid.clone();
    let role: String = h
        .services
        .pool
        .read(move |conn| {
            let r: String = conn.query_row(
                "SELECT pm.role
                 FROM project_memberships pm
                 JOIN projects p ON p.id = pm.project_id
                 WHERE p.project_uid = ?1 AND pm.subject_uid = ?2",
                (puid_db, planner_db),
                |row| row.get(0),
            )?;
            Ok(r)
        })
        .await
        .expect("check initiator project_admin role");
    assert_eq!(role, "project_admin");

    // =========================================================================
    // 4. Meeting Minutes Document -> Tasks Preview (source_refs + doc_links)
    // =========================================================================
    let doc = h
        .services
        .documents
        .create_document(
            &created_puid,
            planner_id,
            &planner_uid,
            "Weekly Launch Sync Minutes",
            vec![
                DocBlockInput {
                    block_uid: Some("blk-min-1".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!({ "text": "TODO: Prepare customer acceptance checklist" }),
                },
                DocBlockInput {
                    block_uid: Some("blk-min-2".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!({ "text": "- Verify backup restore drill before launch" }),
                },
            ],
            now_ms(),
        )
        .await
        .expect("create meeting minutes doc");
    let doc_uid = doc.doc_uid.clone();

    let tasks_before_doc_preview = h.count_table("tasks").await;
    let (st, doc_preview) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{created_puid}/ai/docs/{doc_uid}/to-tasks/preview"),
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({ "instruction": "Extract action items" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={doc_preview}");
    assert_eq!(doc_preview["source_kind"], "doc");
    assert_eq!(doc_preview["source_uid"], doc_uid);
    let doc_plan_uid = doc_preview["plan"]["plan_uid"]
        .as_str()
        .expect("doc plan_uid")
        .to_owned();
    let doc_items = doc_preview["items"].as_array().expect("doc items");
    assert!(doc_items.len() >= 2, "doc_items={doc_preview}");
    assert_eq!(doc_items[0]["after"]["source_doc_uid"], doc_uid);
    assert_eq!(doc_items[0]["after"]["source_block_uid"], "blk-min-1");
    // Preview MUST leave task count unchanged!
    assert_eq!(h.count_table("tasks").await, tasks_before_doc_preview);

    // Submit -> Approve -> Execute extracted tasks plan -> verifies doc_links write-back!
    let (st, doc_sub) = h
        .request_json(
            Method::POST,
            &format!(
                "/api/v1/projects/{created_puid}/ai/change-plans/{doc_plan_uid}/submit-for-approval"
            ),
            &planner_cookie,
            Some(&planner_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "body={doc_sub}");
    let doc_apr_uid = doc_sub["approval"]["approval_uid"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{created_puid}/ai/approvals/{doc_apr_uid}/approve"),
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, doc_run) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{created_puid}/ai/runs"),
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({
                "plan_uid": doc_plan_uid,
                "approval_uid": doc_apr_uid
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={doc_run}");
    assert_eq!(doc_run["run"]["status"], "succeeded");
    assert!(
        h.count_table("doc_links").await >= 2,
        "executing doc-to-tasks plan must persist doc_links back to source blocks"
    );

    // =========================================================================
    // 5. Private AI Session -> Tasks Preview (ownership guard + source refs)
    // =========================================================================
    let (st, ses_created) = h
        .request_json(
            Method::POST,
            "/api/v1/ai/sessions",
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({
                "project_uid": created_puid,
                "title": "Launch Planning Chat"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={ses_created}");
    let session_uid = ses_created["session"]["session_uid"]
        .as_str()
        .expect("session_uid")
        .to_owned();

    let ses_db = session_uid.clone();
    let now = now_ms();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_messages (
                    message_uid, session_uid, role, content, status, created_at_ms
                 ) VALUES (
                    'msg-t122-001', ?1, 'assistant',
                    '1. Draft customer launch FAQ\n2. Run smoke test on staging',
                    'completed', ?2
                 )",
                (ses_db, now),
            )?;
            Ok(())
        })
        .await
        .expect("seed ai_messages");

    // Another project member MUST NOT extract tasks from planner's private AI session!
    let (st, other_ses_err) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{created_puid}/ai/sessions/{session_uid}/to-tasks/preview"),
            &teammate_cookie,
            Some(&teammate_csrf),
            Some(json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "body={other_ses_err}");
    assert_eq!(other_ses_err["code"], "FORBIDDEN");

    let tasks_before_ses = h.count_table("tasks").await;
    let (st, ses_preview) = h
        .request_json(
            Method::POST,
            &format!("/api/v1/projects/{created_puid}/ai/sessions/{session_uid}/to-tasks/preview"),
            &planner_cookie,
            Some(&planner_csrf),
            Some(json!({ "instruction": "Turn conversation into tasks" })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "body={ses_preview}");
    assert_eq!(ses_preview["source_kind"], "ai_session");
    assert_eq!(ses_preview["source_uid"], session_uid);
    let ses_items = ses_preview["items"].as_array().expect("ses items");
    assert!(ses_items.len() >= 2, "ses_items={ses_preview}");
    assert_eq!(ses_items[0]["after"]["source_session_uid"], session_uid);
    assert_eq!(ses_items[0]["after"]["source_message_uid"], "msg-t122-001");
    assert_eq!(h.count_table("tasks").await, tasks_before_ses);
}
