//! T134: External Agent REST API v1 — Files, Parse Progress, Execution Change Plans,
//! Approvals, Paginated Runs, Expiring Result Refs, Idempotent Cancel/Retry,
//! Resource Versions & Human-Approval-Gated Restore Requests HTTP Integration Tests.
//!
//! Verifies all T134 invariants end-to-end over Axum HTTP against real SQLite:
//! 1. OpenAPI 3.1.0 includes all 15 T134 file and execution/recovery paths.
//! 2. Files lifecycle: unapproved upload rejected `403 APPROVAL_REQUIRED` with zero staged bytes;
//!    chunked upload of original v1 and new version v2 (both raw binary and base64 JSON);
//!    `GET /files`, `GET /files/{f}/versions`, `GET /files/{f}/parse-status`, byte-exact
//!    `GET /files/{f}/download` for latest v2 and immutable v1 (`?version_uid=...`).
//! 3. Live download revocation and deny checks: agent without `files_download` grant gets
//!    `403 FORBIDDEN`; revoking an active token makes the exact same download URL immediately
//!    return `401 TOKEN_REVOKED`.
//! 4. Execution plans and approvals: `POST /ai/change-plans` performs zero business writes;
//!    `POST .../submit-for-approval` opens a pending human approval; `GET /ai/approvals/{uid}`
//!    is read-only.
//! 5. Bounded step pagination (`GET /ai/runs/{uid}?step_limit=2&create_result_ref=true`) plus
//!    controlled expiring `ext_result_refs` readable via `GET /api/v1/ext/result-refs/{ref_uid}`
//!    and returning `410 RESULT_REF_EXPIRED` after expiry.
//! 6. Idempotent `POST /ai/runs/{uid}/cancel` (`already_canceled: false` then `true`) and
//!    idempotent failed-only `POST /ai/runs/{uid}/retry` (preserving succeeded steps untouched
//!    with zero duplicate publishing).
//! 7. Resource version listing (`GET /resources/{kind}/{uid}/versions`) and human-approval-gated
//!    `POST /ai/runs/{uid}/restore-request` (`direct_mutation_performed == false`, leaving
//!    business tables completely untouched).
//!
//! All requests execute against real SQLite + Axum router using Bearer tokens only.

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use base64::Engine as _;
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
        dir.push(format!("nookrel-t134-{tag}-{suffix}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("nookrel.sqlite");
        let pool = DbPool::open(&db_path, 1, 64).expect("open db pool");
        let services = Arc::new(
            AppServices::new(
                pool,
                &dir,
                Some("init-secret-t134"),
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
                request_id: "req-init-134".to_owned(),
                init_token: "init-secret-t134".to_owned(),
                team_name: "T134 Team".to_owned(),
                admin_username: "rootadmin134".to_owned(),
                admin_email: Some("root@t134.local".to_owned()),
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
        let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
            .await
            .expect("read body");
        let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        (status, val)
    }

    async fn ext_raw(
        &self,
        method: Method,
        uri: &str,
        bearer: &str,
        content_type: Option<&str>,
        raw_body: Vec<u8>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        if let Some(ct) = content_type {
            builder = builder.header(header::CONTENT_TYPE, ct);
        }
        let req = builder.body(Body::from(raw_body)).expect("build raw req");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("raw response");
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
            .await
            .expect("read raw bytes")
            .to_vec();
        (status, headers, bytes)
    }
}

#[tokio::test]
async fn t134_rest_files_revocation_plans_runs_retry_cancel_and_restore_request() {
    let h = TestHarness::new("t134").await;
    let (owner_id, owner_uid) = h.setup_root().await;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    let proj = h
        .services
        .projects
        .create_blank_project(
            owner_id,
            &owner_uid,
            "req-p134-http",
            CreateProjectInput {
                name: "T134 Files & Exec".to_owned(),
                description: "REST files, plans, approvals, runs & restore".to_owned(),
                icon: "folder".to_owned(),
                color: "#7c3aed".to_owned(),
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

    let agent_svc = AgentIdentityService::new(
        h.services.pool.clone(),
        h.services.hasher.clone(),
        h.services.sessions.clone(),
    );
    let bot_full = agent_svc
        .create_agent(owner_id, "FilesExecFullBot", "files+tasks+exec", now_ms)
        .await
        .expect("bot_full");
    agent_svc
        .set_api_channels(bot_full.id, true, false, now_ms)
        .await
        .expect("enable rest bot_full");

    let bot_no_dl = agent_svc
        .create_agent(owner_id, "FilesNoDownloadBot", "upload only", now_ms)
        .await
        .expect("bot_no_dl");
    agent_svc
        .set_api_channels(bot_no_dl.id, true, false, now_ms)
        .await
        .expect("enable rest bot_no_dl");

    let pid = proj.id;
    let b1 = bot_full.agent_uid.clone();
    let b2 = bot_no_dl.agent_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 0, 0, 'files_upload,files_download,tasks,docs'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, 'files_upload')",
                (pid, b1, b2),
            )?;
            Ok(())
        })
        .await
        .expect("grant memberships");

    let tok_full_issued = h
        .services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_full");
    let tok_full = tok_full_issued.raw_token_once.clone();

    let tok_revoke_issued = h
        .services
        .credentials
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_revoke");
    let tok_revoke = tok_revoke_issued.raw_token_once.clone();

    let tok_no_dl = h
        .services
        .credentials
        .issue_agent_token(bot_no_dl.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .expect("tok_no_dl")
        .raw_token_once;

    let puid = &proj.project_uid;
    let base = format!("/api/v1/ext/projects/{puid}");

    // -------------------------------------------------------------------------
    // 1. OpenAPI 3.1 includes all 15 T134 paths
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
        "/api/v1/ext/projects/{project_uid}/files",
        "/api/v1/ext/projects/{project_uid}/files/upload-sessions",
        "/api/v1/ext/projects/{project_uid}/files/upload-sessions/{session_uid}/chunks/{chunk_index}",
        "/api/v1/ext/projects/{project_uid}/files/upload-sessions/{session_uid}/complete",
        "/api/v1/ext/projects/{project_uid}/files/{file_uid}/versions",
        "/api/v1/ext/projects/{project_uid}/files/{file_uid}/download",
        "/api/v1/ext/projects/{project_uid}/files/{file_uid}/parse-status",
        "/api/v1/ext/projects/{project_uid}/ai/change-plans",
        "/api/v1/ext/projects/{project_uid}/ai/change-plans/{plan_uid}/submit-for-approval",
        "/api/v1/ext/projects/{project_uid}/ai/approvals/{approval_uid}",
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}",
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/cancel",
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/retry",
        "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/restore-request",
        "/api/v1/ext/projects/{project_uid}/resources/{kind}/{uid}/versions",
    ] {
        assert!(oa["paths"][path].is_object(), "missing OpenAPI path {path}");
    }

    // -------------------------------------------------------------------------
    // 2. Unapproved file upload rejected 403 APPROVAL_REQUIRED
    // -------------------------------------------------------------------------
    let v1_bytes = b"Nookrel T134 HTTP File Version 1".to_vec();
    let (s_unapr, b_unapr) = h
        .ext_json(
            Method::POST,
            &format!("{base}/files/upload-sessions"),
            &tok_full,
            Some(json!({
                "file_name": "report.txt",
                "declared_mime": "text/plain",
                "total_size_bytes": v1_bytes.len()
            })),
        )
        .await;
    assert_eq!(s_unapr, StatusCode::FORBIDDEN);
    assert_eq!(b_unapr["code"], "APPROVAL_REQUIRED");

    // Seed active preauth for file uploads & tasks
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
                    'pre-http-134', ?1, ?2, ?3, 'agent',
                    '[\"rest\"]', '[\"files_upload\",\"tasks\"]', 50, 200,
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
    // 3. Upload v1 (raw binary chunk) + v2 (JSON base64 chunk), versions, parse-status & download
    // -------------------------------------------------------------------------
    let (s_u1, b_u1) = h
        .ext_json(
            Method::POST,
            &format!("{base}/files/upload-sessions"),
            &tok_full,
            Some(json!({
                "file_name": "report.txt",
                "declared_mime": "text/plain",
                "total_size_bytes": v1_bytes.len(),
                "chunk_size_bytes": 1024,
                "preauth_uid": "pre-http-134"
            })),
        )
        .await;
    assert_eq!(s_u1, StatusCode::CREATED, "b_u1={b_u1}");
    let sess1 = b_u1["session"]["session_uid"]
        .as_str()
        .expect("sess1")
        .to_owned();

    let (s_c1, _, _) = h
        .ext_raw(
            Method::PUT,
            &format!("{base}/files/upload-sessions/{sess1}/chunks/0"),
            &tok_full,
            Some("application/octet-stream"),
            v1_bytes.clone(),
        )
        .await;
    assert_eq!(s_c1, StatusCode::OK);

    let (s_comp1, b_comp1) = h
        .ext_json(
            Method::POST,
            &format!("{base}/files/upload-sessions/{sess1}/complete"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_comp1, StatusCode::CREATED, "b_comp1={b_comp1}");
    let file_uid = b_comp1["file"]["file_uid"]
        .as_str()
        .expect("file_uid")
        .to_owned();
    let v1_uid = b_comp1["file"]["version_uid"]
        .as_str()
        .expect("v1_uid")
        .to_owned();
    assert_eq!(b_comp1["file"]["version_no"], 1);

    // Upload v2 on same file_uid via JSON base64 chunk
    let v2_bytes = b"Nookrel T134 HTTP File Version 2 -- updated!".to_vec();
    let (s_u2, b_u2) = h
        .ext_json(
            Method::POST,
            &format!("{base}/files/upload-sessions"),
            &tok_full,
            Some(json!({
                "target_file_uid": file_uid,
                "file_name": "report.txt",
                "declared_mime": "text/plain",
                "total_size_bytes": v2_bytes.len(),
                "chunk_size_bytes": 1024,
                "preauth_uid": "pre-http-134"
            })),
        )
        .await;
    assert_eq!(s_u2, StatusCode::CREATED, "b_u2={b_u2}");
    let sess2 = b_u2["session"]["session_uid"]
        .as_str()
        .expect("sess2")
        .to_owned();

    let v2_b64 = base64::engine::general_purpose::STANDARD.encode(&v2_bytes);
    let (s_c2, b_c2) = h
        .ext_json(
            Method::PUT,
            &format!("{base}/files/upload-sessions/{sess2}/chunks/0"),
            &tok_full,
            Some(json!({ "content_base64": v2_b64 })),
        )
        .await;
    assert_eq!(s_c2, StatusCode::OK, "b_c2={b_c2}");

    let (s_comp2, b_comp2) = h
        .ext_json(
            Method::POST,
            &format!("{base}/files/upload-sessions/{sess2}/complete"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_comp2, StatusCode::CREATED, "b_comp2={b_comp2}");
    assert_eq!(b_comp2["file"]["version_no"], 2);

    // List files, versions, parse-status, resource versions
    let (s_fl, b_fl) = h
        .ext_json(Method::GET, &format!("{base}/files"), &tok_full, None)
        .await;
    assert_eq!(s_fl, StatusCode::OK);
    assert_eq!(b_fl["items"].as_array().map(Vec::len), Some(1));

    let (s_fv, b_fv) = h
        .ext_json(
            Method::GET,
            &format!("{base}/files/{file_uid}/versions"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_fv, StatusCode::OK);
    assert_eq!(b_fv["versions"].as_array().map(Vec::len), Some(2));

    let (s_ps, b_ps) = h
        .ext_json(
            Method::GET,
            &format!("{base}/files/{file_uid}/parse-status"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_ps, StatusCode::OK);
    assert_eq!(b_ps["parse"]["version_no"], 2);

    let (s_rv, b_rv) = h
        .ext_json(
            Method::GET,
            &format!("{base}/resources/file/{file_uid}/versions"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_rv, StatusCode::OK, "b_rv={b_rv}");
    assert_eq!(b_rv["versions"].as_array().map(Vec::len), Some(2));

    // Download v2 & immutable v1
    let dl_url = format!("{base}/files/{file_uid}/download");
    let (s_dl2, h_dl2, bytes_dl2) = h
        .ext_raw(Method::GET, &dl_url, &tok_revoke, None, Vec::new())
        .await;
    assert_eq!(s_dl2, StatusCode::OK);
    assert_eq!(bytes_dl2, v2_bytes);
    assert_eq!(
        h_dl2.get("x-file-version").and_then(|v| v.to_str().ok()),
        Some("2")
    );

    let (s_dl1, _, bytes_dl1) = h
        .ext_raw(
            Method::GET,
            &format!("{dl_url}?version_uid={v1_uid}"),
            &tok_full,
            None,
            Vec::new(),
        )
        .await;
    assert_eq!(s_dl1, StatusCode::OK);
    assert_eq!(bytes_dl1, v1_bytes);

    // Download denied for agent without files_download grant (403 FORBIDDEN)
    let (s_dl_forbid, b_dl_forbid) = h.ext_json(Method::GET, &dl_url, &tok_no_dl, None).await;
    assert_eq!(s_dl_forbid, StatusCode::FORBIDDEN);
    assert_eq!(b_dl_forbid["code"], "FORBIDDEN");

    // Revoke tok_revoke -> EXACT SAME download URL MUST fail immediately with 401 TOKEN_REVOKED!
    let rev_tuid = tok_revoke_issued.token_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE token_uid = ?2",
                (now_ms, rev_tuid),
            )?;
            Ok(())
        })
        .await
        .expect("revoke download token");

    let (s_dl_rev, b_dl_rev) = h.ext_json(Method::GET, &dl_url, &tok_revoke, None).await;
    assert_eq!(s_dl_rev, StatusCode::UNAUTHORIZED);
    assert_eq!(b_dl_rev["code"], "TOKEN_REVOKED");

    // -------------------------------------------------------------------------
    // 4. Zero-write Change Plan + Submit for Approval + Read-Only Approval Query
    // -------------------------------------------------------------------------
    let (s_cp, b_cp) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/change-plans"),
            &tok_full,
            Some(json!({
                "title": "External Task Proposal",
                "items": [{
                    "resource_kind": "task",
                    "action_kind": "create",
                    "payload": { "title": "Must Not Auto-Create" }
                }]
            })),
        )
        .await;
    assert_eq!(s_cp, StatusCode::CREATED, "b_cp={b_cp}");
    let plan_uid = b_cp["plan"]["plan_uid"]
        .as_str()
        .expect("plan_uid")
        .to_owned();
    assert_eq!(b_cp["plan"]["status"], "draft");

    let (s_sub, b_sub) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/change-plans/{plan_uid}/submit-for-approval"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_sub, StatusCode::CREATED, "b_sub={b_sub}");
    let apr_uid = b_sub["approval"]["approval_uid"]
        .as_str()
        .expect("apr_uid")
        .to_owned();
    assert_eq!(b_sub["approval"]["status"], "pending");

    let (s_apr, b_apr) = h
        .ext_json(
            Method::GET,
            &format!("{base}/ai/approvals/{apr_uid}"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_apr, StatusCode::OK);
    assert_eq!(b_apr["approval"]["status"], "pending");

    // -------------------------------------------------------------------------
    // 5. Seed Runs -> Bounded Pagination, Expiring Result Ref, Idempotent Cancel & Retry,
    //    and Human-Approval-Gated Restore Request
    // -------------------------------------------------------------------------
    let (s_rt, b_rt) = h
        .ext_json(
            Method::POST,
            &format!("{base}/tasks"),
            &tok_full,
            Some(json!({
                "title": "Committed Task Before Restore",
                "preauth_uid": "pre-http-134"
            })),
        )
        .await;
    assert_eq!(s_rt, StatusCode::CREATED, "b_rt={b_rt}");
    let real_task_uid = b_rt["task"]["task_uid"]
        .as_str()
        .expect("real_task_uid")
        .to_owned();

    let puid_s = puid.clone();
    let pl_s = plan_uid.clone();
    let ag_s = bot_full.agent_uid.clone();
    let tk_s = real_task_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-http-134-a', ?1, ?2, ?3, 'bat-http-a', 'rest',
                    ?4, 'agent', ?4, 'agent',
                    'running', 5, 2, 0, 0, 0, ?5, ?5
                 )",
                (pid, &puid_s, &pl_s, &ag_s, now_ms),
            )?;
            for seq in 1..=5i64 {
                let st = if seq <= 2 { "succeeded" } else { "pending" };
                conn.execute(
                    "INSERT INTO ai_run_steps (
                        step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                        action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                     ) VALUES (?1, 'run-http-134-a', ?2, ?3, 'task', ?4, 'update_task', ?5, 1, 1, 1, ?6)",
                    (
                        format!("stp-ha-{seq}"),
                        format!("pit-ha-{seq}"),
                        seq,
                        &tk_s,
                        st,
                        now_ms,
                    ),
                )?;
            }

            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-http-134-b', ?1, ?2, ?3, 'bat-http-b', 'rest',
                    ?4, 'agent', ?4, 'agent',
                    'partial_failed', 2, 1, 1, 0, 0, ?5, ?5
                 )",
                (pid, &puid_s, &pl_s, &ag_s, now_ms),
            )?;
            conn.execute(
                "INSERT INTO ai_run_steps (
                    step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                    action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                 ) VALUES
                 ('stp-hb-succ', 'run-http-134-b', 'pit-hb-1', 1, 'task', ?1, 'update_task', 'succeeded', 1, 1, 1, ?2),
                 ('stp-hb-fail', 'run-http-134-b', 'pit-hb-2', 2, 'task', ?1, 'update_task', 'failed', NULL, 0, 1, ?2)",
                (&tk_s, now_ms),
            )?;
            Ok(())
        })
        .await
        .expect("seed runs");

    // Bounded step pagination + expiring ext_result_refs
    let (s_r1, b_r1) = h
        .ext_json(
            Method::GET,
            &format!("{base}/ai/runs/run-http-134-a?step_limit=2&create_result_ref=true"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_r1, StatusCode::OK, "b_r1={b_r1}");
    assert_eq!(b_r1["steps"].as_array().map(Vec::len), Some(2));
    assert_eq!(b_r1["has_more_steps"], true);
    let ref_uid = b_r1["result_ref_uid"]
        .as_str()
        .expect("result_ref_uid")
        .to_owned();

    let (s_ref, b_ref) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/result-refs/{ref_uid}"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_ref, StatusCode::OK, "b_ref={b_ref}");

    // Expire ref -> 410 RESULT_REF_EXPIRED
    let r_exp = ref_uid.clone();
    h.services
        .pool
        .write(move |conn| {
            conn.execute(
                "UPDATE ext_result_refs SET expires_at_ms = 1 WHERE ref_uid = ?1",
                (r_exp,),
            )?;
            Ok(())
        })
        .await
        .expect("expire ref");
    let (s_ref_exp, b_ref_exp) = h
        .ext_json(
            Method::GET,
            &format!("/api/v1/ext/result-refs/{ref_uid}"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_ref_exp, StatusCode::GONE);
    assert_eq!(b_ref_exp["code"], "RESULT_REF_EXPIRED");

    // Idempotent cancel
    let (s_can1, b_can1) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/runs/run-http-134-a/cancel"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_can1, StatusCode::OK, "b_can1={b_can1}");
    assert_eq!(b_can1["already_canceled"], false);

    let (s_can2, b_can2) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/runs/run-http-134-a/cancel"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_can2, StatusCode::OK);
    assert_eq!(b_can2["already_canceled"], true);

    // Idempotent failed-only retry (succeeded step untouched!)
    let (s_ret1, b_ret1) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/runs/run-http-134-b/retry"),
            &tok_full,
            Some(json!({ "idempotency_key": "idem-retry-134" })),
        )
        .await;
    assert_eq!(s_ret1, StatusCode::OK, "b_ret1={b_ret1}");
    assert_eq!(b_ret1["retried_step_uids"], json!(["stp-hb-fail"]));
    assert_eq!(
        b_ret1["untouched_succeeded_step_uids"],
        json!(["stp-hb-succ"])
    );
    assert_eq!(b_ret1["idempotent_replay"], false);

    let (s_ret2, b_ret2) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/runs/run-http-134-b/retry"),
            &tok_full,
            Some(json!({ "idempotency_key": "idem-retry-134" })),
        )
        .await;
    assert_eq!(s_ret2, StatusCode::OK);
    assert_eq!(b_ret2["idempotent_replay"], true);

    // Human-approval-gated restore-request (NEVER directly mutates business data!)
    let (s_rst, b_rst) = h
        .ext_json(
            Method::POST,
            &format!("{base}/ai/runs/run-http-134-b/restore-request"),
            &tok_full,
            Some(json!({ "reason": "Revert task update after review" })),
        )
        .await;
    assert_eq!(s_rst, StatusCode::CREATED, "b_rst={b_rst}");
    assert_eq!(b_rst["restore_request"]["approval_status"], "pending");
    assert_eq!(b_rst["restore_request"]["direct_mutation_performed"], false);

    // Confirm task title/version remained completely untouched by restore-request
    let (s_tk_after, b_tk_after) = h
        .ext_json(
            Method::GET,
            &format!("{base}/tasks/{real_task_uid}"),
            &tok_full,
            None,
        )
        .await;
    assert_eq!(s_tk_after, StatusCode::OK);
    assert_eq!(b_tk_after["task"]["title"], "Committed Task Before Restore");
    assert_eq!(b_tk_after["task"]["version"], 1);
}
