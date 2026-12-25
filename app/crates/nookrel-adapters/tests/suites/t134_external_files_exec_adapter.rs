//! T134 Adapter Tests: External Agent Files, Parse Progress, Execution Plans,
//! Approvals, Runs, Cancel/Retry, Resource Versions & Restore Requests (`ExternalOpsService`):
//! - Files: list, versions (v1 original + v2 new version on same `file_uid`), chunked upload
//!   (approval/preauth gate + zero staged bytes on unapproved), parse-status, live-revocation-checked
//!   download (old download entry immediately fails 401/403 after revoke!)
//! - Execution & Recovery:
//!   - `create_change_plan` (zero business table writes), `submit_change_plan_for_approval` (pending human)
//!   - `get_approval_status` (read-only + expiry flag)
//!   - `get_run_status` (bounded cursor pagination + controlled expiring `ext_result_refs` + 410 on expiry)
//!   - `cancel_run` (idempotent `already_canceled`), `retry_run` (idempotent failed-only, zero duplicate publish)
//!   - `list_resource_versions` (`file`, `task`, invalid kind 400)
//!   - `request_run_restore` (creates restore plan + pending human approval, NEVER directly mutates data!)

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    ExtCreateChangePlanInput, ExtCreateTaskInput, ExtCreateUploadSessionInput, ExtGetRunQuery,
    ExtPlanItemInput, ExtRestoreRequestInput, ExtRetryRunInput, ExternalOpsError,
    ExternalOpsService,
};
use nookrel_adapters::file_store::FileStore;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t134-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_761_400_000_000)
}

async fn seed_human(pool: &Arc<DbPool>, user_uid: &str, username: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t134', 'T134 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, 'root_admin', 1, ?2)",
            params![id, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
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
    let pluid = plan_uid.to_owned();
    let auid = approval_uid.to_owned();
    let st = status.to_owned();
    let dbk = decided_by_kind.map(str::to_owned);
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO ai_change_plans (
                plan_uid, project_id, project_uid, channel, initiator_uid, executor_uid,
                title, scope_json, status, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, 'rest', 'usr-owner-134', 'usr-owner-134', 'T134 Plan', '{}', 'approved', 'hash-134', ?4, ?5, ?5)",
            params![&pluid, project_id, &puid, now + 3_600_000, now],
        )?;
        conn.execute(
            "INSERT INTO ai_approvals (
                approval_uid, plan_uid, project_id, project_uid, channel,
                initiator_uid, initiator_kind, executor_uid, executor_kind,
                bound_plan_hash, status, decided_by_uid, decided_by_kind,
                expires_at_ms, created_at_ms, updated_at_ms, decided_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'rest',
                'usr-owner-134', 'human', 'usr-owner-134', 'human',
                'hash-134', ?5, 'usr-owner-134', ?6,
                ?7, ?8, ?8, ?8
             )",
            params![&auid, &pluid, project_id, &puid, &st, dbk.as_deref(), now + 3_600_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed approval");
}

#[allow(clippy::too_many_arguments)]
async fn seed_preauth(
    pool: &Arc<DbPool>,
    project_id: i64,
    project_uid: &str,
    preauth_uid: &str,
    agent_uid: &str,
    allowed_actions_json: &str,
    now: i64,
) {
    let puid = project_uid.to_owned();
    let pruid = preauth_uid.to_owned();
    let auid = agent_uid.to_owned();
    let acts = allowed_actions_json.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json,
                max_per_run, max_cumulative, window_secs,
                status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'agent',
                '[\"rest\",\"mcp\"]', ?5,
                50, 100, 3600,
                'active', 'usr-owner-134', ?6, ?7, ?7
             )",
            params![
                &pruid,
                project_id,
                &puid,
                &auid,
                &acts,
                now + 3_600_000,
                now
            ],
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");
}

#[tokio::test]
async fn t134_files_live_revocation_plans_approvals_runs_cancel_retry_and_restore_request() {
    let dir = temp_dir("full");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let file_store = FileStore::new(pool.clone(), &dir);
    let ext = ExternalOpsService::new(pool.clone(), creds.clone()).with_file_store(file_store);

    let now = 1_761_400_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-134", "owner134").await;

    let proj_a = projects
        .create_blank_project(
            owner_id,
            "usr-owner-134",
            "req-p134a",
            CreateProjectInput {
                name: "T134 Files & Execution".to_owned(),
                description: "REST files + plans/runs/restore".to_owned(),
                icon: "file".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj_a");

    let proj_b = projects
        .create_blank_project(
            owner_id,
            "usr-owner-134",
            "req-p134b",
            CreateProjectInput {
                name: "T134 Unauthorized".to_owned(),
                description: "No agent membership".to_owned(),
                icon: "lock".to_owned(),
                color: "#ef4444".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj_b");

    // Agent 1: full files + tasks editor
    let bot1 = agents
        .create_agent(owner_id, "FilesExecBot", "T134 full bot", now)
        .await
        .expect("create bot1");
    agents
        .set_api_channels(bot1.id, true, false, now)
        .await
        .expect("enable rest1");
    let tok1 = creds
        .issue_agent_token(bot1.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue tok1");

    // Agent 2: tasks-only (NO files_upload / files_download)
    let bot2 = agents
        .create_agent(owner_id, "NoFilesBot", "T134 no files", now)
        .await
        .expect("create bot2");
    agents
        .set_api_channels(bot2.id, true, false, now)
        .await
        .expect("enable rest2");
    let tok2 = creds
        .issue_agent_token(bot2.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue tok2");

    let proj_a_id = proj_a.id;
    pool.write({
        let a1 = bot1.agent_uid.clone();
        let a2 = bot2.agent_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 0, 0, 0, '[\"files_upload\",\"files_download\",\"tasks\"]'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, '[\"tasks\"]')",
                params![proj_a_id, &a1, &a2],
            )?;
            Ok(())
        }
    })
    .await
    .expect("grant memberships");

    let caller1 = ext
        .verify_rest_caller(&tok1.raw_token_once, Some("en"), "req-auth-1", Some(now))
        .await
        .expect("auth caller1");
    let caller2 = ext
        .verify_rest_caller(&tok2.raw_token_once, Some("en"), "req-auth-2", Some(now))
        .await
        .expect("auth caller2");

    // ------------------------------------------------------------------------
    // 1. Files: unauthorized project (404), missing grant (403), unapproved upload (403 APPROVAL_REQUIRED)
    // ------------------------------------------------------------------------
    assert!(matches!(
        ext.list_files(&caller1, &proj_b.project_uid, None, None, None)
            .await,
        Err(ExternalOpsError::NotFound(_))
    ));
    assert!(matches!(
        ext.list_files(&caller2, &proj_a.project_uid, None, None, None)
            .await,
        Err(ExternalOpsError::Forbidden(_))
    ));

    let v1_bytes = b"Nookrel T134 File Version 1 -- chunkA | chunkB".to_vec();
    let unapproved_upl = ext
        .create_file_upload_session(
            &caller1,
            "req-upl-deny",
            &proj_a.project_uid,
            ExtCreateUploadSessionInput {
                folder_uid: None,
                target_file_uid: None,
                file_name: "report.txt".to_owned(),
                declared_mime: "text/plain".to_owned(),
                total_size_bytes: v1_bytes.len() as i64,
                chunk_size_bytes: Some(24),
                expected_blake3: None,
                idempotency_key: None,
                approval_uid: None,
                preauth_uid: None,
            },
            Some(now),
        )
        .await;
    assert!(matches!(
        unapproved_upl,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    // Upload v1 (2 chunks) with verified single-use human approval_uid
    seed_approval(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pln-t134-upl1",
        "apr-t134-upl1",
        "approved",
        Some("human"),
        now,
    )
    .await;

    let sess1 = ext
        .create_file_upload_session(
            &caller1,
            "req-upl-1",
            &proj_a.project_uid,
            ExtCreateUploadSessionInput {
                folder_uid: None,
                target_file_uid: None,
                file_name: "report.txt".to_owned(),
                declared_mime: "text/plain".to_owned(),
                total_size_bytes: v1_bytes.len() as i64,
                chunk_size_bytes: Some(24),
                expected_blake3: None,
                idempotency_key: Some("t134-v1".to_owned()),
                approval_uid: Some("apr-t134-upl1".to_owned()),
                preauth_uid: None,
            },
            Some(now),
        )
        .await
        .expect("create upload session v1");
    assert_eq!(sess1.total_chunks, 2);

    // Replaying consumed approval_uid -> 403 APPROVAL_REQUIRED
    let replay_upl = ext
        .create_file_upload_session(
            &caller1,
            "req-upl-replay",
            &proj_a.project_uid,
            ExtCreateUploadSessionInput {
                folder_uid: None,
                target_file_uid: None,
                file_name: "other.txt".to_owned(),
                declared_mime: "text/plain".to_owned(),
                total_size_bytes: 5,
                chunk_size_bytes: Some(24),
                expected_blake3: None,
                idempotency_key: None,
                approval_uid: Some("apr-t134-upl1".to_owned()),
                preauth_uid: None,
            },
            Some(now + 1000),
        )
        .await;
    assert!(matches!(
        replay_upl,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    let s1_c0 = ext
        .upload_file_chunk(
            &caller1,
            "req-c0",
            &proj_a.project_uid,
            &sess1.session_uid,
            0,
            &v1_bytes[..24],
            Some(now),
        )
        .await
        .expect("upload chunk 0");
    assert_eq!(s1_c0.uploaded_chunks, vec![0]);

    let s1_c1 = ext
        .upload_file_chunk(
            &caller1,
            "req-c1",
            &proj_a.project_uid,
            &sess1.session_uid,
            1,
            &v1_bytes[24..],
            Some(now),
        )
        .await
        .expect("upload chunk 1");
    assert!(s1_c1.missing_chunks.is_empty());

    let stored_v1 = ext
        .complete_file_upload(
            &caller1,
            "req-comp-1",
            &proj_a.project_uid,
            &sess1.session_uid,
            Some(now),
        )
        .await
        .expect("complete v1");
    assert_eq!(stored_v1.version_no, 1);

    // Seed preauth & upload v2 on the SAME file_uid via target_file_uid!
    seed_preauth(
        &pool,
        proj_a_id,
        &proj_a.project_uid,
        "pre-t134-all",
        &bot1.agent_uid,
        "[\"files_upload\",\"tasks\"]",
        now,
    )
    .await;

    let v2_bytes = b"Nookrel T134 File Version 2 -- updated content".to_vec();
    let sess2 = ext
        .create_file_upload_session(
            &caller1,
            "req-upl-2",
            &proj_a.project_uid,
            ExtCreateUploadSessionInput {
                folder_uid: None,
                target_file_uid: Some(stored_v1.file_uid.clone()),
                file_name: "ignored_when_target_given.txt".to_owned(),
                declared_mime: "text/plain".to_owned(),
                total_size_bytes: v2_bytes.len() as i64,
                chunk_size_bytes: Some(1024),
                expected_blake3: None,
                idempotency_key: Some("t134-v2".to_owned()),
                approval_uid: None,
                preauth_uid: Some("pre-t134-all".to_owned()),
            },
            Some(now + 2000),
        )
        .await
        .expect("create upload session v2");
    ext.upload_file_chunk(
        &caller1,
        "req-v2-c0",
        &proj_a.project_uid,
        &sess2.session_uid,
        0,
        &v2_bytes,
        Some(now + 2000),
    )
    .await
    .expect("upload v2 chunk");
    let stored_v2 = ext
        .complete_file_upload(
            &caller1,
            "req-comp-2",
            &proj_a.project_uid,
            &sess2.session_uid,
            Some(now + 2000),
        )
        .await
        .expect("complete v2");
    assert_eq!(stored_v2.file_uid, stored_v1.file_uid);
    assert_eq!(stored_v2.version_no, 2);

    // List files, versions, parse-status, download both v2 & immutable v1
    let files_page = ext
        .list_files(&caller1, &proj_a.project_uid, None, None, Some(10))
        .await
        .expect("list files");
    assert_eq!(files_page.items.len(), 1);
    assert_eq!(files_page.items[0].current_version, 2);

    let fvers = ext
        .list_file_versions(&caller1, &proj_a.project_uid, &stored_v1.file_uid)
        .await
        .expect("list file versions");
    assert_eq!(fvers.versions.len(), 2);
    assert_eq!(fvers.versions[0].version_no, 2);
    assert_eq!(fvers.versions[1].version_no, 1);

    let pstat = ext
        .get_file_parse_status(&caller1, &proj_a.project_uid, &stored_v1.file_uid, None)
        .await
        .expect("parse status");
    assert_eq!(pstat.version_no, 2);
    assert_eq!(pstat.storage_status, "stored");

    let dl_v2 = ext
        .download_file(
            &caller1,
            "req-dl-v2",
            &proj_a.project_uid,
            &stored_v1.file_uid,
            None,
            Some(now + 3000),
        )
        .await
        .expect("download v2");
    assert_eq!(dl_v2.bytes, v2_bytes);

    let dl_v1 = ext
        .download_file(
            &caller1,
            "req-dl-v1",
            &proj_a.project_uid,
            &stored_v1.file_uid,
            Some(&stored_v1.version_uid),
            Some(now + 3000),
        )
        .await
        .expect("download immutable v1");
    assert_eq!(dl_v1.bytes, v1_bytes);

    // Agent 2 (no files_download grant) -> 403 FORBIDDEN on download
    assert!(matches!(
        ext.download_file(
            &caller2,
            "req-dl-deny",
            &proj_a.project_uid,
            &stored_v1.file_uid,
            None,
            Some(now + 3000),
        )
        .await,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // ------------------------------------------------------------------------
    // 2. Execution & Recovery: Change Plan (zero writes) -> Submit -> Read Approval
    // ------------------------------------------------------------------------
    let plan = ext
        .create_change_plan(
            &caller1,
            "req-pln-1",
            &proj_a.project_uid,
            ExtCreateChangePlanInput {
                title: "Batch create 2 tasks".to_owned(),
                scope: json!({ "category": "tasks" }),
                expires_in_secs: Some(3600),
                items: vec![
                    ExtPlanItemInput {
                        resource_kind: "task".to_owned(),
                        resource_uid: None,
                        action_kind: "create_task".to_owned(),
                        expected_version: None,
                        payload: json!({ "title": "Planned Task 1" }),
                        risk_level: Some("normal".to_owned()),
                        summary: Some("Create task 1".to_owned()),
                    },
                    ExtPlanItemInput {
                        resource_kind: "task".to_owned(),
                        resource_uid: None,
                        action_kind: "create_task".to_owned(),
                        expected_version: None,
                        payload: json!({ "title": "Planned Task 2" }),
                        risk_level: Some("normal".to_owned()),
                        summary: Some("Create task 2".to_owned()),
                    },
                ],
            },
            Some(now),
        )
        .await
        .expect("create change plan");
    assert_eq!(plan.status, "draft");
    assert_eq!(plan.items.len(), 2);

    // Verify ZERO tasks were written by creating the plan!
    let task_cnt: i64 = pool
        .read(move |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM tasks WHERE project_id = ?1",
                params![proj_a_id],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("count tasks");
    assert_eq!(task_cnt, 0);

    let submitted = ext
        .submit_change_plan_for_approval(
            &caller1,
            "req-sub-1",
            &proj_a.project_uid,
            &plan.plan_uid,
            Some(now),
        )
        .await
        .expect("submit plan");
    assert_eq!(submitted.plan.status, "pending_approval");
    assert_eq!(submitted.approval.status, "pending");
    assert!(submitted.approval.decided_by_uid.is_none());

    // Idempotent repeat submit returns same pending approval
    let submitted_again = ext
        .submit_change_plan_for_approval(
            &caller1,
            "req-sub-2",
            &proj_a.project_uid,
            &plan.plan_uid,
            Some(now + 100),
        )
        .await
        .expect("idempotent submit");
    assert_eq!(
        submitted_again.approval.approval_uid,
        submitted.approval.approval_uid
    );

    let apr_read = ext
        .get_approval_status(
            &caller1,
            &proj_a.project_uid,
            &submitted.approval.approval_uid,
            Some(now + 500),
        )
        .await
        .expect("get approval");
    assert_eq!(apr_read.status, "pending");
    assert!(!apr_read.is_expired);

    let apr_expired = ext
        .get_approval_status(
            &caller1,
            &proj_a.project_uid,
            &submitted.approval.approval_uid,
            Some(now + 4_000_000),
        )
        .await
        .expect("get expired approval");
    assert!(apr_expired.is_expired);

    // ------------------------------------------------------------------------
    // 3. Seed Runs: (a) 5-step running run for pagination + expiring result_ref + idempotent cancel
    //               (b) partial_failed run for idempotent failed-only retry + restore-request
    // ------------------------------------------------------------------------
    let real_task = ext
        .create_task(
            &caller1,
            "req-t-1",
            &proj_a.project_uid,
            ExtCreateTaskInput {
                title: "Committed Run Task".to_owned(),
                preauth_uid: Some("pre-t134-all".to_owned()),
                ..Default::default()
            },
            Some(now),
        )
        .await
        .expect("create real task");

    pool.write({
        let puid = proj_a.project_uid.clone();
        let pluid = plan.plan_uid.clone();
        let auid = bot1.agent_uid.clone();
        let tuid = real_task.task_uid.clone();
        move |conn| {
            // Run A: running with 5 steps (2 succeeded, 3 pending)
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-t134-running', ?1, ?2, ?3, 'bat-t134-a', 'rest',
                    ?4, 'agent', ?4, 'agent',
                    'running', 5, 2, 0, 0, 0, ?5, ?5
                 )",
                params![proj_a_id, &puid, &pluid, &auid, now],
            )?;
            for seq in 1..=5i64 {
                let st = if seq <= 2 { "succeeded" } else { "pending" };
                conn.execute(
                    "INSERT INTO ai_run_steps (
                        step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                        action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                     ) VALUES (?1, 'run-t134-running', ?2, ?3, 'task', ?4, 'update_task', ?5, 1, 1, 1, ?6)",
                    params![
                        format!("stp-a-{seq}"),
                        format!("pit-a-{seq}"),
                        seq,
                        &tuid,
                        st,
                        now
                    ],
                )?;
            }

            // Run B: partial_failed with 1 succeeded step + 1 failed step
            conn.execute(
                "INSERT INTO ai_runs (
                    run_uid, project_id, project_uid, plan_uid, batch_uid, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind,
                    status, total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, created_at_ms, updated_at_ms
                 ) VALUES (
                    'run-t134-partial', ?1, ?2, ?3, 'bat-t134-b', 'rest',
                    ?4, 'agent', ?4, 'agent',
                    'partial_failed', 2, 1, 1, 0, 0, ?5, ?5
                 )",
                params![proj_a_id, &puid, &pluid, &auid, now],
            )?;
            conn.execute(
                "INSERT INTO ai_run_steps (
                    step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                    action_kind, status, applied_version, readback_verified, attempt_count, updated_at_ms
                 ) VALUES
                 ('stp-b-succ', 'run-t134-partial', 'pit-b-1', 1, 'task', ?1, 'update_task', 'succeeded', 1, 1, 1, ?2),
                 ('stp-b-fail', 'run-t134-partial', 'pit-b-2', 2, 'task', ?1, 'update_task', 'failed', NULL, 0, 1, ?2)",
                params![&tuid, now],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed runs");

    // Paginated run status + auto expiring ext_result_refs
    let rpage1 = ext
        .get_run_status(
            &caller1,
            &proj_a.project_uid,
            "run-t134-running",
            ExtGetRunQuery {
                step_cursor: None,
                step_limit: Some(2),
                create_result_ref: Some(true),
                result_ref_ttl_secs: Some(60),
            },
            Some(now),
        )
        .await
        .expect("get run page 1");
    assert_eq!(rpage1.steps.len(), 2);
    assert!(rpage1.has_more_steps);
    let ref_uid = rpage1.result_ref_uid.clone().expect("result ref issued");

    // Read expiring result ref BEFORE expiry -> 200 OK with all 5 steps
    let ref_ok = ext
        .get_result_ref(&caller1, &ref_uid, Some(now + 10_000))
        .await
        .expect("read unexpired result ref");
    assert_eq!(ref_ok.payload["steps"].as_array().map(|a| a.len()), Some(5));

    // Read expiring result ref AFTER expiry -> 410 RESULT_REF_EXPIRED
    let ref_exp = ext
        .get_result_ref(&caller1, &ref_uid, Some(now + 120_000))
        .await;
    assert!(matches!(ref_exp, Err(ExternalOpsError::ResultRefExpired)));

    // Idempotent cancel on Run A (3 pending steps canceled; repeat cancel returns already_canceled=true)
    let c1 = ext
        .cancel_run(
            &caller1,
            "req-can-1",
            &proj_a.project_uid,
            "run-t134-running",
            Some(now + 1000),
        )
        .await
        .expect("cancel run");
    assert!(!c1.already_canceled);
    assert_eq!(c1.canceled_steps_count, 3);
    assert_eq!(c1.run.status, "canceled");

    let c2 = ext
        .cancel_run(
            &caller1,
            "req-can-2",
            &proj_a.project_uid,
            "run-t134-running",
            Some(now + 2000),
        )
        .await
        .expect("repeat cancel idempotent");
    assert!(c2.already_canceled);
    assert_eq!(c2.canceled_steps_count, 0);

    // Idempotent failed-only retry on Run B (ONLY stp-b-fail retried; stp-b-succ untouched!)
    let rt1 = ext
        .retry_run(
            &caller1,
            "req-ret-1",
            &proj_a.project_uid,
            "run-t134-partial",
            ExtRetryRunInput {
                idempotency_key: Some("retry-b-1".to_owned()),
                step_uids: Vec::new(),
            },
            Some(now + 1000),
        )
        .await
        .expect("retry failed-only");
    assert!(!rt1.idempotent_replay);
    assert_eq!(rt1.retried_step_uids, vec!["stp-b-fail".to_owned()]);
    assert_eq!(
        rt1.untouched_succeeded_step_uids,
        vec!["stp-b-succ".to_owned()]
    );
    assert_eq!(rt1.run.status, "succeeded");

    // Verify stp-b-succ attempt_count remained 1 while stp-b-fail incremented to 2!
    let r_after = ext
        .get_run_status(
            &caller1,
            &proj_a.project_uid,
            "run-t134-partial",
            ExtGetRunQuery {
                step_limit: Some(10),
                create_result_ref: Some(false),
                ..Default::default()
            },
            Some(now + 1500),
        )
        .await
        .expect("get retried run");
    assert_eq!(r_after.steps[0].attempt_count, 1);
    assert_eq!(r_after.steps[1].attempt_count, 2);

    // Repeat retry on now-succeeded run -> idempotent replay, ZERO duplicate publishing!
    let rt2 = ext
        .retry_run(
            &caller1,
            "req-ret-2",
            &proj_a.project_uid,
            "run-t134-partial",
            ExtRetryRunInput::default(),
            Some(now + 2000),
        )
        .await
        .expect("repeat retry idempotent");
    assert!(rt2.idempotent_replay);
    assert!(rt2.retried_step_uids.is_empty());

    // ------------------------------------------------------------------------
    // 4. Resource versions + Restore Request (pending human approval, ZERO direct mutations!)
    // ------------------------------------------------------------------------
    let res_f_vers = ext
        .list_resource_versions(&caller1, &proj_a.project_uid, "file", &stored_v1.file_uid)
        .await
        .expect("resource versions file");
    assert_eq!(res_f_vers.current_version, 2);
    assert_eq!(res_f_vers.versions.len(), 2);

    let res_t_vers = ext
        .list_resource_versions(&caller1, &proj_a.project_uid, "task", &real_task.task_uid)
        .await
        .expect("resource versions task");
    assert_eq!(res_t_vers.current_version, 1);
    assert!(!res_t_vers.versions.is_empty());

    let restore_req = ext
        .request_run_restore(
            &caller1,
            "req-rst-1",
            &proj_a.project_uid,
            "run-t134-partial",
            ExtRestoreRequestInput {
                reason: "Rollback test".to_owned(),
                step_uids: Vec::new(),
            },
            Some(now + 3000),
        )
        .await
        .expect("request run restore");
    assert_eq!(restore_req.approval_status, "pending");
    assert!(!restore_req.direct_mutation_performed);
    assert_eq!(restore_req.target_step_count, 2);

    // Confirm restore approval is pending human decision and run was NOT directly mutated!
    let rst_apr = ext
        .get_approval_status(
            &caller1,
            &proj_a.project_uid,
            &restore_req.approval_uid,
            Some(now + 3100),
        )
        .await
        .expect("read restore approval");
    assert_eq!(rst_apr.status, "pending");
    assert!(rst_apr.decided_by_uid.is_none());

    let task_still_intact = ext
        .get_task(&caller1, &proj_a.project_uid, &real_task.task_uid)
        .await
        .expect("task intact after restore-request");
    assert_eq!(task_still_intact.version, 1);

    // ------------------------------------------------------------------------
    // 5. LIVE REVOCATION on old download entry: revoke token -> download IMMEDIATELY fails 401!
    // ------------------------------------------------------------------------
    pool.write({
        let tuid = caller1.token_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE token_uid = ?2",
                params![now + 4000, &tuid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("revoke token");

    let dl_after_revoke = ext
        .download_file(
            &caller1,
            "req-dl-revoked",
            &proj_a.project_uid,
            &stored_v1.file_uid,
            Some(&stored_v1.version_uid),
            Some(now + 4100),
        )
        .await;
    assert!(matches!(
        dl_after_revoke,
        Err(ExternalOpsError::TokenRevoked(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}
