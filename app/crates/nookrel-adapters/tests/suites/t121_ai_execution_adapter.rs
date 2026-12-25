//! T121 Adapter Tests: AI Execution Runtime (all 8 PRD §10.4 states), Conditional Writes,
//! Independent Post-Write Readback Verification Failure (never marks `succeeded`),
//! 2nd-Item Partial Failure + Failed-Only Retry (`attempt_count` untouched on succeeded items),
//! Mid-Run Cancel (unstarted `canceled`, committed preserved), Batch Restore Protecting
//! Subsequent Manual Edits (`restore_conflict`), Idempotency, Activity Attribution, and
//! Browser-Agent Direct-Write Gate.

use nookrel_adapters::activity::{ActivityQuery, ActivityService};
use nookrel_adapters::ai_approvals::{AiApprovalService, ApprovePlanInput};
use nookrel_adapters::ai_change_plans::{
    AiChangePlanService, CreateChangePlanInput, CreateChangePlanItemInput,
};
use nookrel_adapters::ai_execution::{
    AiExecutionError, AiExecutionService, AiRunStatus, AiRunStepStatus, CreateRunInput,
    RetryRunInput,
};
use nookrel_adapters::ai_policy::AiPolicyService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::notifications::NotificationService;
use nookrel_adapters::offboarding::OffboardingService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t121-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    crate::test_support::TempDirGuard::from_existing(dir)
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_750_000_000_000)
}

async fn seed_user(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    account_kind: &str,
    team_role: &str,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let ak = account_kind.to_owned();
    let tr = team_role.to_owned();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t121', 'T121 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'zh-CN', ?4, 'active', ?5, ?5)",
            params![uid, uname, unorm, ak, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, tr, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

async fn seed_task(pool: &Arc<DbPool>, project_id: i64, task_uid: &str, title: &str) {
    let tuid = task_uid.to_owned();
    let ttl = title.to_owned();
    let now = wall_now_ms();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO tasks (
                task_uid, project_id, title, description, status, priority,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
             ) VALUES (?1, ?2, ?3, 'initial', 'todo', 'medium', 'usr-admin-121', 'usr-admin-121', ?4, ?4, 1)",
            params![tuid, project_id, ttl, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed task");
}

#[tokio::test]
async fn t121_execution_readback_partial_retry_cancel_restore_and_agent_gate() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let plans = AiChangePlanService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
    let policy = AiPolicyService::new(pool.clone());
    let execution = AiExecutionService::new(
        pool.clone(),
        approvals.clone(),
        policy.clone(),
        edit_lock.clone(),
        notifications.clone(),
        activity.clone(),
    );
    let offboarding = OffboardingService::new(pool.clone());

    let now = wall_now_ms();
    let admin_id = seed_user(&pool, "usr-admin-121", "admin121", "human", "root_admin").await;

    let proj = projects
        .create_blank_project(
            admin_id,
            "usr-admin-121",
            "req-p121",
            CreateProjectInput {
                name: "T121 Exec Project".to_owned(),
                description: "Execution runtime & recovery".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    // Provision a Browser Agent via OffboardingService::configure_agent_web_login.
    let agent = offboarding
        .create_agent(
            "usr-admin-121",
            "Browser Bot 121",
            "Task execution agent",
            "usr-admin-121",
            false,
            false,
            "req-ag-c",
            now,
        )
        .await
        .expect("create agent");
    let web_cfg = offboarding
        .configure_agent_web_login(
            "usr-admin-121",
            &agent.agent_uid,
            true,
            Some("bot121web"),
            Some("BotPass!123456"),
            "req-ag-web",
            now,
        )
        .await
        .expect("enable agent web login");
    assert!(web_cfg.web_login_enabled);
    let bot_user_uid = web_cfg.web_user_uid.expect("web_user_uid");

    let ag_uid_db = agent.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                granted_actions, explicit_deny_actions,
                allow_export, allow_delete_own, allow_shared_layout
             ) VALUES (?1, ?2, 'agent', 'agent', 'view_project,edit_content', '', 0, 0, 0)",
            params![proj.id, ag_uid_db],
        )?;
        Ok(())
    })
    .await
    .expect("grant agent membership");

    // 1. Browser-Agent direct-write gate denies unapproved write with ApprovalRequired.
    let gate_err = execution
        .authorize_browser_agent_direct_write(
            &bot_user_uid,
            Some(&agent.agent_uid),
            "req-gate-1",
            None,
            None,
            "PATCH",
            "/api/v1/projects/p/tasks/t1",
            None,
        )
        .await
        .expect_err("unapproved direct write must fail");
    assert!(matches!(gate_err, AiExecutionError::ApprovalRequired(_)));

    // 2. Seed 2 tasks for batch execution, partial failure on 2nd item, failed-only retry, and restore conflict!
    seed_task(&pool, proj.id, "tsk-121-a", "Task A Original").await;
    seed_task(&pool, proj.id, "tsk-121-b", "Task B Original").await;

    // 2a. Pending confirmation state when no approval_uid supplied and no pre-auth exists.
    let plan_batch = plans
        .create_plan(
            &bot_user_uid,
            false,
            "req-pl-batch",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: Some(agent.agent_uid.clone()),
                channel: Some("browser_agent".to_owned()),
                title: "Two-Task Batch Update".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(3600),
                source_inputs: vec![],
                items: vec![
                    CreateChangePlanItemInput {
                        item_key: "t-a".to_owned(),
                        resource_kind: "task".to_owned(),
                        resource_uid: Some("tsk-121-a".to_owned()),
                        action_kind: "update".to_owned(),
                        risk_level: Some("normal".to_owned()),
                        depends_on_keys: vec![],
                        source_refs: vec![],
                        before: Some(json!({ "title": "Task A Original" })),
                        after: json!({ "title": "Task A Updated", "status": "in_progress" }),
                        amount_delta: None,
                        token_usage_estimate: Some(120),
                    },
                    CreateChangePlanItemInput {
                        item_key: "t-b".to_owned(),
                        resource_kind: "task".to_owned(),
                        resource_uid: Some("tsk-121-b".to_owned()),
                        action_kind: "update".to_owned(),
                        risk_level: Some("normal".to_owned()),
                        depends_on_keys: vec![],
                        source_refs: vec![],
                        before: Some(json!({ "title": "Task B Original" })),
                        after: json!({ "title": "Task B Updated", "status": "in_progress" }),
                        amount_delta: None,
                        token_usage_estimate: Some(120),
                    },
                ],
            },
        )
        .await
        .expect("create batch plan");

    let pending_run = execution
        .create_and_execute_run(
            "usr-admin-121",
            true,
            "req-run-pend",
            &puid,
            CreateRunInput {
                plan_uid: plan_batch.plan_uid.clone(),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("pending confirmation run");
    assert_eq!(pending_run.status, AiRunStatus::PendingConfirmation);

    // 2b. Submit & human-approve, hold edit_lease on task B so step 1 succeeds & step 2 fails (`partial_failed`)!
    let (_, apr_batch) = approvals
        .submit_plan_for_approval(
            &bot_user_uid,
            false,
            "req-sub-b",
            &puid,
            &plan_batch.plan_uid,
            None,
        )
        .await
        .expect("submit batch");
    let approved_batch = approvals
        .approve(
            "usr-admin-121",
            true,
            "req-apr-b",
            &puid,
            &apr_batch.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("human approves agent batch");

    // Lock task B to force partial failure on 2nd item!
    let lock_b = edit_lock
        .acquire_lease(
            "task:tsk-121-b",
            "usr-admin-121",
            "human",
            60_000,
            wall_now_ms(),
        )
        .await
        .expect("lock task B");

    let partial_run = execution
        .create_and_execute_run(
            "usr-admin-121",
            true,
            "req-run-exec",
            &puid,
            CreateRunInput {
                plan_uid: plan_batch.plan_uid.clone(),
                approval_uid: Some(approved_batch.approval_uid.clone()),
                idempotency_key: Some("idem-batch-121".to_owned()),
                model_uid: Some("mdl-121".to_owned()),
                model_id: Some("mock-v1".to_owned()),
                tool_names: vec!["update_task".to_owned()],
                prompt_tokens: 100,
                completion_tokens: 50,
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("execute partial batch");
    assert_eq!(partial_run.status, AiRunStatus::PartialFailed);
    assert_eq!(partial_run.succeeded_steps, 1);
    assert_eq!(partial_run.failed_steps, 1);
    assert_eq!(partial_run.steps[0].status, AiRunStepStatus::Succeeded);
    assert!(partial_run.steps[0].readback_verified);
    assert_eq!(partial_run.steps[0].attempt_count, 1);
    assert_eq!(partial_run.steps[1].status, AiRunStepStatus::Failed);
    assert_eq!(partial_run.steps[1].error_code, "RESOURCE_LOCKED");
    assert_eq!(partial_run.steps[1].attempt_count, 1);

    // Idempotency replay returns the exact same run_uid with zero duplicate writes!
    let replay_run = execution
        .create_and_execute_run(
            "usr-admin-121",
            true,
            "req-run-replay",
            &puid,
            CreateRunInput {
                plan_uid: plan_batch.plan_uid.clone(),
                approval_uid: Some(approved_batch.approval_uid.clone()),
                idempotency_key: Some("idem-batch-121".to_owned()),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("idempotent replay");
    assert_eq!(replay_run.run_uid, partial_run.run_uid);

    // Release lock on task B & retry failed steps ONLY -> step 1 stays attempt_count=1, step 2 succeeds!
    edit_lock
        .release_lease("task:tsk-121-b", &lock_b.lease_token)
        .await
        .expect("release lock B");
    let retried_run = execution
        .retry_failed_steps(
            "usr-admin-121",
            true,
            "req-retry-b",
            &puid,
            &partial_run.run_uid,
            RetryRunInput::default(),
            None,
        )
        .await
        .expect("retry failed only");
    assert_eq!(retried_run.status, AiRunStatus::Succeeded);
    assert_eq!(
        retried_run.steps[0].attempt_count, 1,
        "succeeded step MUST NOT be re-run"
    );
    assert_eq!(retried_run.steps[1].attempt_count, 2);
    assert!(retried_run.steps[1].readback_verified);

    // Verify Activity attribution records independent Agent identity (`agt-...`, `agent`, `browser_agent`).
    let acts = activity
        .list_activity(
            "usr-admin-121",
            ActivityQuery {
                project_uid: Some(puid.clone()),
                ..ActivityQuery::default()
            },
        )
        .await
        .expect("list activity");
    assert!(
        acts.iter().any(|a| a.actor_uid == agent.agent_uid
            && a.actor_kind == "agent"
            && a.channel == "browser_agent"),
        "expected browser_agent activity entry with canonical agent_uid"
    );

    // 3. Subsequent manual edit to task A -> batch restore reverts task B & preserves task A (`restore_conflict`)!
    pool.write(|conn| {
        conn.execute(
            "UPDATE tasks SET title = 'Task A Human Edit', version = version + 1 WHERE task_uid = 'tsk-121-a'",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("manual edit task A");

    let restored = execution
        .restore_run_batch(
            "usr-admin-121",
            true,
            "req-restore",
            &puid,
            &retried_run.run_uid,
            None,
        )
        .await
        .expect("restore run batch");
    assert_eq!(restored.status, AiRunStatus::Restored);
    assert_eq!(
        restored.recovery_report.restored_resources,
        vec!["tsk-121-b"]
    );
    assert_eq!(restored.recovery_report.conflicts.len(), 1);
    assert_eq!(
        restored.recovery_report.conflicts[0].resource_uid,
        "tsk-121-a"
    );

    let (title_a, title_b): (String, String) = pool
        .read(|conn| {
            let a: String = conn.query_row(
                "SELECT title FROM tasks WHERE task_uid = 'tsk-121-a'",
                [],
                |r| r.get(0),
            )?;
            let b: String = conn.query_row(
                "SELECT title FROM tasks WHERE task_uid = 'tsk-121-b'",
                [],
                |r| r.get(0),
            )?;
            Ok((a, b))
        })
        .await
        .expect("read tasks after restore");
    assert_eq!(
        title_a, "Task A Human Edit",
        "later manual edit MUST be preserved"
    );
    assert_eq!(
        title_b, "Task B Original",
        "unmodified item MUST be restored"
    );

    // 4. Readback verification mismatch NEVER reports `succeeded` (R10/10.4#2c).
    seed_task(&pool, proj.id, "tsk-121-rb", "Readback Original").await;
    let plan_rb = plans
        .create_plan(
            "usr-admin-121",
            true,
            "req-pl-rb",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: None,
                channel: Some("builtin_ai".to_owned()),
                title: "Readback Verify Plan".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(3600),
                source_inputs: vec![],
                items: vec![CreateChangePlanItemInput {
                    item_key: "rb-1".to_owned(),
                    resource_kind: "task".to_owned(),
                    resource_uid: Some("tsk-121-rb".to_owned()),
                    action_kind: "update".to_owned(),
                    risk_level: Some("normal".to_owned()),
                    depends_on_keys: vec![],
                    source_refs: vec![],
                    before: Some(json!({ "title": "Readback Original" })),
                    after: json!({ "title": "Readback Updated" }),
                    amount_delta: None,
                    token_usage_estimate: Some(40),
                }],
            },
        )
        .await
        .expect("create rb plan");
    let (_, apr_rb) = approvals
        .submit_plan_for_approval(
            "usr-admin-121",
            true,
            "req-sub-rb",
            &puid,
            &plan_rb.plan_uid,
            None,
        )
        .await
        .expect("submit rb");
    let approved_rb = approvals
        .approve(
            "usr-admin-121",
            true,
            "req-apr-rb",
            &puid,
            &apr_rb.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve rb");
    let failed_rb = execution
        .create_and_execute_run(
            "usr-admin-121",
            true,
            "req-run-rb",
            &puid,
            CreateRunInput {
                plan_uid: plan_rb.plan_uid.clone(),
                approval_uid: Some(approved_rb.approval_uid.clone()),
                inject_readback_mismatch_seq: Some(1),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("run with readback mismatch");
    assert_eq!(failed_rb.status, AiRunStatus::Failed);
    assert_eq!(
        failed_rb.steps[0].error_code,
        "READBACK_VERIFICATION_FAILED"
    );
    assert!(!failed_rb.steps[0].readback_verified);

    // 5. Mid-run cancel marks unstarted pending steps `canceled` & preserves committed step!
    seed_task(&pool, proj.id, "tsk-121-c1", "Cancel Step 1").await;
    seed_task(&pool, proj.id, "tsk-121-c2", "Cancel Step 2").await;
    let plan_c = plans
        .create_plan(
            "usr-admin-121",
            true,
            "req-pl-c",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: None,
                channel: Some("builtin_ai".to_owned()),
                title: "Mid-Run Cancel Plan".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(3600),
                source_inputs: vec![],
                items: vec![
                    CreateChangePlanItemInput {
                        item_key: "c-1".to_owned(),
                        resource_kind: "task".to_owned(),
                        resource_uid: Some("tsk-121-c1".to_owned()),
                        action_kind: "update".to_owned(),
                        risk_level: Some("normal".to_owned()),
                        depends_on_keys: vec![],
                        source_refs: vec![],
                        before: Some(json!({ "title": "Cancel Step 1" })),
                        after: json!({ "title": "Cancel Step 1 Done" }),
                        amount_delta: None,
                        token_usage_estimate: Some(40),
                    },
                    CreateChangePlanItemInput {
                        item_key: "c-2".to_owned(),
                        resource_kind: "task".to_owned(),
                        resource_uid: Some("tsk-121-c2".to_owned()),
                        action_kind: "update".to_owned(),
                        risk_level: Some("normal".to_owned()),
                        depends_on_keys: vec![],
                        source_refs: vec![],
                        before: Some(json!({ "title": "Cancel Step 2" })),
                        after: json!({ "title": "Cancel Step 2 Should Not Run" }),
                        amount_delta: None,
                        token_usage_estimate: Some(40),
                    },
                ],
            },
        )
        .await
        .expect("create cancel plan");
    let (_, apr_c) = approvals
        .submit_plan_for_approval(
            "usr-admin-121",
            true,
            "req-sub-c",
            &puid,
            &plan_c.plan_uid,
            None,
        )
        .await
        .expect("submit cancel");
    let approved_c = approvals
        .approve(
            "usr-admin-121",
            true,
            "req-apr-c",
            &puid,
            &apr_c.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve cancel");
    let paused_run = execution
        .create_and_execute_run(
            "usr-admin-121",
            true,
            "req-run-c",
            &puid,
            CreateRunInput {
                plan_uid: plan_c.plan_uid.clone(),
                approval_uid: Some(approved_c.approval_uid.clone()),
                pause_after_step_seq: Some(1),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("paused running");
    assert_eq!(paused_run.status, AiRunStatus::Running);
    assert_eq!(paused_run.steps[0].status, AiRunStepStatus::Succeeded);
    assert_eq!(paused_run.steps[1].status, AiRunStepStatus::Pending);

    let canceled_run = execution
        .cancel_run(
            "usr-admin-121",
            true,
            "req-cancel",
            &puid,
            &paused_run.run_uid,
            None,
        )
        .await
        .expect("cancel run");
    assert_eq!(canceled_run.status, AiRunStatus::Canceled);
    assert_eq!(canceled_run.steps[0].status, AiRunStepStatus::Succeeded);
    assert_eq!(canceled_run.steps[1].status, AiRunStepStatus::Canceled);

    // Audit P0: Browser-Agent direct-write pre-auth MUST enforce `max_cumulative` via `ai_preauth_usage`.
    let pre_now = 1_761_600_000_000i64;
    let pre_pid = proj.id;
    let pre_puid = puid.clone();
    let pre_ag = agent.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json,
                max_per_run, max_cumulative, window_secs,
                allow_auto_complete, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                'pre-121-cap', ?1, ?2, ?3, 'agent',
                '[\"browser_agent\"]', '[\"*\"]',
                1, 2, 3600,
                0, 'active', 'usr-admin-121', ?4, ?5, ?5
             )",
            params![pre_pid, pre_puid, pre_ag, pre_now + 3_600_000, pre_now],
        )?;
        Ok(())
    })
    .await
    .expect("seed browser preauth cap");

    let task_path = format!("/api/v1/projects/{puid}/tasks/t1");
    for i in 1..=2 {
        execution
            .authorize_browser_agent_direct_write(
                &bot_user_uid,
                Some(&agent.agent_uid),
                &format!("req-cap-ok-{i}"),
                None,
                Some("pre-121-cap"),
                "PATCH",
                &task_path,
                Some(pre_now + i * 1_000),
            )
            .await
            .expect("within max_cumulative=2 should succeed");
    }
    let cap_exceeded = execution
        .authorize_browser_agent_direct_write(
            &bot_user_uid,
            Some(&agent.agent_uid),
            "req-cap-deny-3",
            None,
            Some("pre-121-cap"),
            "PATCH",
            &task_path,
            Some(pre_now + 3_000),
        )
        .await;
    assert!(matches!(
        cap_exceeded,
        Err(AiExecutionError::ApprovalRequired(_))
    ));
}
