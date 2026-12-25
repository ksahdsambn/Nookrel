//! T131: External Agent REST API v1 — Tasks, Comments & Block-Scoped Documents
//! HTTP Integration Tests.
//!
//! Verifies all T131 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. OpenAPI 3.1.0 includes all T131 task, comment, and document paths.
//! 2. Missing or rejected human approval returns `403 APPROVAL_REQUIRED` with ZERO writes;
//!    single-use human approval succeeds once and fails replay with `403 APPROVAL_REQUIRED`.
//! 3. Task CRUD and readback: create, list, get, update, stale `expected_version` returning
//!    `409 VERSION_CONFLICT` with `current_version` and ZERO overwrite, normal complete on
//!    human-assigned task succeeding (`status == "done"`).
//! 4. Hard delivery-flow guard: `POST .../tasks/{task_uid}/complete` on an Agent-assigned task
//!    MUST return `409 AGENT_TASK_REQUIRES_DELIVERY_FLOW` and leave task status untouched.
//! 5. Task comments: create and cursor-paginated readback.
//! 6. Category grant isolation: tasks-only agent gets `403 FORBIDDEN` on docs endpoints;
//!    unauthorized project returns `404 NOT_FOUND` zero-leak.
//! 7. Block-scoped document operations: create, list, get, read stable `block_uid`s, zero-write
//!    `diff-preview`, `local-edit` preserving untouched `block_uid` and `content_hash` verbatim,
//!    stale `expected_version` returning `409 VERSION_CONFLICT`, and version history readback.
//!
//! All requests execute against real SQLite + Axum router using Bearer tokens only.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::credentials::TokenChannel;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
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
        dir.push(format!("nookrel-t131-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t131"),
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

    async fn setup_root(&self) -> (i64, String) {
        let init = self
            .services
            .bootstrap
            .initialize(InitRequest {
                request_id: "req-init-131".to_owned(),
                init_token: "init-secret-t131".to_owned(),
                team_name: "T131 Team".to_owned(),
                admin_username: "rootadmin131".to_owned(),
                admin_email: Some("root@t131.local".to_owned()),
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
             ) VALUES (?1, ?2, ?3, 'rest', 'usr-admin-131', 'usr-admin-131', 'T131 HTTP Plan', '{}', 'approved', 'hash-131', ?4, ?5, ?5)",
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
                'usr-admin-131', 'human', 'usr-admin-131', 'human',
                'hash-131', ?5, 'usr-admin-131', ?6,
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
async fn t131_rest_tasks_comments_docs_approval_conflicts_and_delivery_guard() {
    let h = TestHarness::new("t131").await;
    let (owner_id, owner_uid) = h.setup_root().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p131-http",
            CreateProjectInput {
                name: "T131 REST Project".to_owned(),
                description: "Tasks & Docs REST integration".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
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
            "req-p131-unauth",
            CreateProjectInput {
                name: "Private T131 Project".to_owned(),
                description: "No agent membership".to_owned(),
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
        .create_agent(owner_id, "TaskDocHttpBot", "tasks+docs", now_ms)
        .await
        .expect("bot_full");
    agent_svc
        .set_api_channels(bot_full.id, true, false, now_ms)
        .await
        .expect("enable rest bot_full");

    let bot_tasks_only = agent_svc
        .create_agent(owner_id, "TasksOnlyHttpBot", "tasks only", now_ms)
        .await
        .expect("bot_tasks_only");
    agent_svc
        .set_api_channels(bot_tasks_only.id, true, false, now_ms)
        .await
        .expect("enable rest bot_tasks_only");

    let pid = proj.id;
    let b1 = bot_full.agent_uid.clone();
    let b2 = bot_tasks_only.agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 0, 0, 0, 'tasks,docs'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, 'tasks')",
                (pid, b1, b2),
            )?;
            Ok(())
        })
        .await
        .expect("grant agents");

    let tok_full = h
        .services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_full")
        .raw_token_once;
    let tok_tasks_only = h
        .services
        .credentials
        .issue_agent_token(
            bot_tasks_only.id,
            TokenChannel::Rest,
            None,
            3_600_000,
            now_ms,
        )
        .await
        .expect("tok_tasks_only")
        .raw_token_once;

    let puid = &proj.project_uid;
    let tasks_uri = format!("/api/v1/ext/projects/{puid}/tasks");
    let docs_uri = format!("/api/v1/ext/projects/{puid}/docs");

    // -------------------------------------------------------------------------
    // 1. OpenAPI 3.1 includes all T131 paths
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
        "/api/v1/ext/projects/{project_uid}/tasks",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/complete",
        "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/comments",
        "/api/v1/ext/projects/{project_uid}/docs",
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}",
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/blocks",
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/diff-preview",
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/local-edit",
        "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/versions",
    ] {
        assert!(oa["paths"][path].is_object(), "missing OpenAPI path {path}");
    }

    // -------------------------------------------------------------------------
    // 2. Missing & rejected approval -> 403 APPROVAL_REQUIRED & ZERO writes
    // -------------------------------------------------------------------------
    seed_approval(
        &h.services.pool,
        proj.id,
        puid,
        "pln-http-rej",
        "apr-http-rej",
        "rejected",
        Some("human"),
        now_ms,
    )
    .await;
    let (s_no_apr, b_no_apr) = h
        .ext_json(
            Method::POST,
            &tasks_uri,
            &tok_full,
            Some(json!({ "title": "Must Not Exist" })),
        )
        .await;
    assert_eq!(s_no_apr, StatusCode::FORBIDDEN);
    assert_eq!(b_no_apr["code"], "APPROVAL_REQUIRED");

    let (s_rej, b_rej) = h
        .ext_json(
            Method::POST,
            &tasks_uri,
            &tok_full,
            Some(json!({
                "title": "Rejected Task",
                "approval_uid": "apr-http-rej"
            })),
        )
        .await;
    assert_eq!(s_rej, StatusCode::FORBIDDEN);
    assert_eq!(b_rej["code"], "APPROVAL_REQUIRED");

    // Verify zero tasks were created
    let (s_list0, b_list0) = h.ext_json(Method::GET, &tasks_uri, &tok_full, None).await;
    assert_eq!(s_list0, StatusCode::OK);
    assert_eq!(b_list0["items"].as_array().map(Vec::len), Some(0));

    // Single-use human approval succeeds once, then replay is rejected 403 APPROVAL_REQUIRED
    seed_approval(
        &h.services.pool,
        proj.id,
        puid,
        "pln-http-once",
        "apr-http-once",
        "approved",
        Some("human"),
        now_ms,
    )
    .await;
    let (s_t1, b_t1) = h
        .ext_json(
            Method::POST,
            &tasks_uri,
            &tok_full,
            Some(json!({
                "title": "Human Deliverable v1",
                "assignee_uid": owner_uid,
                "approval_uid": "apr-http-once"
            })),
        )
        .await;
    assert_eq!(s_t1, StatusCode::CREATED, "b_t1={b_t1}");
    let t1_uid = b_t1["task"]["task_uid"]
        .as_str()
        .expect("t1_uid")
        .to_owned();
    assert_eq!(b_t1["task"]["version"], 1);

    let (s_replay_apr, b_replay_apr) = h
        .ext_json(
            Method::POST,
            &tasks_uri,
            &tok_full,
            Some(json!({
                "title": "Replay Approval Attempt",
                "approval_uid": "apr-http-once"
            })),
        )
        .await;
    assert_eq!(s_replay_apr, StatusCode::FORBIDDEN);
    assert_eq!(b_replay_apr["code"], "APPROVAL_REQUIRED");

    // Seed active preauth for remaining task/comment/doc write verification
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
                    'pre-http-131', ?1, ?2, ?3, 'agent',
                    '[\"rest\"]', '[\"tasks\",\"docs\"]', 20, 50,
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
    // 3. Task Update, Stale 409 VERSION_CONFLICT (no overwrite) & Normal Complete
    // -------------------------------------------------------------------------
    let t1_uri = format!("{tasks_uri}/{t1_uid}");
    let (s_upd, b_upd) = h
        .ext_json(
            Method::PATCH,
            &t1_uri,
            &tok_full,
            Some(json!({
                "expected_version": 1,
                "title": "Human Deliverable v2",
                "status": "in_progress",
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_upd, StatusCode::OK, "b_upd={b_upd}");
    assert_eq!(b_upd["task"]["version"], 2);

    let (s_stale, b_stale) = h
        .ext_json(
            Method::PATCH,
            &t1_uri,
            &tok_full,
            Some(json!({
                "expected_version": 1,
                "title": "Stale Overwrite Attempt",
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_stale, StatusCode::CONFLICT, "b_stale={b_stale}");
    assert_eq!(b_stale["code"], "VERSION_CONFLICT");
    assert_eq!(b_stale["current_version"], 2);

    let (s_rb1, b_rb1) = h.ext_json(Method::GET, &t1_uri, &tok_full, None).await;
    assert_eq!(s_rb1, StatusCode::OK);
    assert_eq!(b_rb1["task"]["title"], "Human Deliverable v2");

    // Normal complete succeeds on human-assigned task
    let (s_comp, b_comp) = h
        .ext_json(
            Method::POST,
            &format!("{t1_uri}/complete"),
            &tok_full,
            Some(json!({
                "expected_version": 2,
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_comp, StatusCode::OK, "b_comp={b_comp}");
    assert_eq!(b_comp["task"]["status"], "done");
    assert_eq!(b_comp["task"]["version"], 3);

    // -------------------------------------------------------------------------
    // 4. Hard Guard: Agent-Assigned Task Complete -> 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW
    // -------------------------------------------------------------------------
    let (s_ta, b_ta) = h
        .ext_json(
            Method::POST,
            &tasks_uri,
            &tok_full,
            Some(json!({
                "title": "Agent Assigned Task",
                "status": "in_progress",
                "assignee_uid": bot_full.agent_uid,
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_ta, StatusCode::CREATED, "b_ta={b_ta}");
    let ta_uid = b_ta["task"]["task_uid"]
        .as_str()
        .expect("ta_uid")
        .to_owned();
    assert_eq!(b_ta["task"]["assignee_kind"], "agent");

    let (s_acomp, b_acomp) = h
        .ext_json(
            Method::POST,
            &format!("{tasks_uri}/{ta_uid}/complete"),
            &tok_full,
            Some(json!({
                "expected_version": 1,
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_acomp, StatusCode::CONFLICT, "b_acomp={b_acomp}");
    assert_eq!(b_acomp["code"], "AGENT_TASK_REQUIRES_DELIVERY_FLOW");

    let (s_ta_rb, b_ta_rb) = h
        .ext_json(
            Method::GET,
            &format!("{tasks_uri}/{ta_uid}"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_ta_rb, StatusCode::OK);
    assert_eq!(b_ta_rb["task"]["status"], "in_progress");
    assert_eq!(b_ta_rb["task"]["version"], 1);

    // -------------------------------------------------------------------------
    // 5. Task Comments create & cursor readback
    // -------------------------------------------------------------------------
    let cmt_uri = format!("{tasks_uri}/{ta_uid}/comments");
    let (s_cmt, b_cmt) = h
        .ext_json(
            Method::POST,
            &cmt_uri,
            &tok_full,
            Some(json!({
                "body": "External REST agent progress comment",
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_cmt, StatusCode::CREATED, "b_cmt={b_cmt}");
    assert_eq!(b_cmt["comment"]["author_kind"], "agent");

    let (s_cmts, b_cmts) = h.ext_json(Method::GET, &cmt_uri, &tok_full, None).await;
    assert_eq!(s_cmts, StatusCode::OK);
    assert_eq!(b_cmts["items"].as_array().map(Vec::len), Some(1));

    // -------------------------------------------------------------------------
    // 6. Category Grant & Project Scope Isolation (403 & 404)
    // -------------------------------------------------------------------------
    let (s_forbid_doc, b_forbid_doc) = h
        .ext_json(Method::GET, &docs_uri, &tok_tasks_only, None)
        .await;
    assert_eq!(s_forbid_doc, StatusCode::FORBIDDEN);
    assert_eq!(b_forbid_doc["code"], "FORBIDDEN");

    let (s_unauth_t, _) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/projects/{}/tasks", unauth_proj.project_uid),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_unauth_t, StatusCode::NOT_FOUND);

    // -------------------------------------------------------------------------
    // 7. Block-Scoped Doc Operations (create, blocks, diff-preview, local-edit, 409, versions)
    // -------------------------------------------------------------------------
    let (s_dc, b_dc) = h
        .ext_json(
            Method::POST,
            &docs_uri,
            &tok_full,
            Some(json!({
                "title": "Design RFC",
                "blocks": [
                    { "block_uid": "blk-h1", "block_type": "heading", "attrs": { "level": 1 }, "plain_text": "Overview" },
                    { "block_uid": "blk-p1", "block_type": "paragraph", "content": [{ "type": "text", "text": "Draft body v1" }] },
                    { "block_uid": "blk-p2", "block_type": "paragraph", "plain_text": "Untouched footer block" }
                ],
                "preauth_uid": "pre-http-131"
            })),
        )
        .await;
    assert_eq!(s_dc, StatusCode::CREATED, "b_dc={b_dc}");
    let doc_uid = b_dc["doc"]["doc_uid"].as_str().expect("doc_uid").to_owned();
    assert_eq!(b_dc["doc"]["current_version"], 1);
    let orig_h1_hash = b_dc["doc"]["blocks"][0]["content_hash"]
        .as_str()
        .expect("h1 hash")
        .to_owned();
    let orig_p2_hash = b_dc["doc"]["blocks"][2]["content_hash"]
        .as_str()
        .expect("p2 hash")
        .to_owned();

    let doc_uri = format!("{docs_uri}/{doc_uid}");
    let (s_blks, b_blks) = h
        .ext_json(Method::GET, &format!("{doc_uri}/blocks"), &tok_full, None)
        .await;
    assert_eq!(s_blks, StatusCode::OK);
    assert_eq!(b_blks["blocks"].as_array().map(Vec::len), Some(3));

    // Zero-write diff-preview
    let edit_payload = json!({
        "expected_version": 1,
        "ops": [
            {
                "op": "update",
                "block_uid": "blk-p1",
                "content": [{ "type": "text", "text": "Updated body v2" }]
            }
        ],
        "preauth_uid": "pre-http-131"
    });
    let (s_dp, b_dp) = h
        .ext_json(
            Method::POST,
            &format!("{doc_uri}/diff-preview"),
            &tok_full,
            Some(edit_payload.clone()),
        )
        .await;
    assert_eq!(s_dp, StatusCode::OK, "b_dp={b_dp}");
    assert_eq!(b_dp["diff"]["base_version"], 1);
    assert_eq!(b_dp["diff"]["next_version"], 2);
    assert_eq!(
        b_dp["diff"]["untouched_block_uids"],
        json!(["blk-h1", "blk-p2"])
    );

    // Confirm diff-preview performed ZERO writes
    let (s_dg1, b_dg1) = h.ext_json(Method::GET, &doc_uri, &tok_full, None).await;
    assert_eq!(s_dg1, StatusCode::OK);
    assert_eq!(b_dg1["doc"]["current_version"], 1);

    // Apply block-scoped local edit -> untouched blocks stay verbatim!
    let (s_le, b_le) = h
        .ext_json(
            Method::POST,
            &format!("{doc_uri}/local-edit"),
            &tok_full,
            Some(edit_payload.clone()),
        )
        .await;
    assert_eq!(s_le, StatusCode::OK, "b_le={b_le}");
    assert_eq!(b_le["doc"]["current_version"], 2);
    assert_eq!(b_le["doc"]["blocks"][0]["block_uid"], "blk-h1");
    assert_eq!(b_le["doc"]["blocks"][0]["content_hash"], orig_h1_hash);
    assert_eq!(b_le["doc"]["blocks"][1]["plain_text"], "Updated body v2");
    assert_eq!(b_le["doc"]["blocks"][2]["block_uid"], "blk-p2");
    assert_eq!(b_le["doc"]["blocks"][2]["content_hash"], orig_p2_hash);

    // Replaying stale expected_version=1 on local-edit MUST fail 409 VERSION_CONFLICT
    let (s_doc_stale, b_doc_stale) = h
        .ext_json(
            Method::POST,
            &format!("{doc_uri}/local-edit"),
            &tok_full,
            Some(edit_payload),
        )
        .await;
    assert_eq!(s_doc_stale, StatusCode::CONFLICT);
    assert_eq!(b_doc_stale["code"], "VERSION_CONFLICT");
    assert_eq!(b_doc_stale["current_version"], 2);

    // Version history readback
    let (s_vers, b_vers) = h
        .ext_json(Method::GET, &format!("{doc_uri}/versions"), &tok_full, None)
        .await;
    assert_eq!(s_vers, StatusCode::OK);
    assert!(
        b_vers["versions"]
            .as_array()
            .is_some_and(|arr| arr.len() >= 2)
    );
}
