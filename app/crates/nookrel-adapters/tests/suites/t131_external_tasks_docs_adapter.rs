//! T131 Adapter Tests: External Agent Tasks, Comments & Documents (`ExternalOpsService`):
//! - Verified human `approval_uid` single-use consumption & rejected/missing approval zero-write
//! - Active `ai_pre_authorizations` low-risk write allowance
//! - Task list/get/create/update/normal-complete/comments + readback
//! - Stale `expected_version` -> `409 VERSION_CONFLICT` (zero overwrite)
//! - Hard guard: `complete_task` on Agent-assigned task -> `409 AGENT_TASK_REQUIRES_DELIVERY_FLOW`
//! - Doc list/get/create/read-blocks/diff-preview (zero writes)/local-edit preserving untouched
//!   `block_uid`s & `content_hash` verbatim/versions
//! - Per-category grant enforcement (`tasks` vs `docs`)

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    ExtCompleteTaskInput, ExtCreateCommentInput, ExtCreateDocInput, ExtCreateTaskInput,
    ExtDocBlockEditOp, ExtDocBlockInput, ExtDocLocalEditInput, ExtListTasksQuery,
    ExtUpdateTaskInput, ExternalOpsError, ExternalOpsService,
};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_contracts::Locale;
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
    let dir = std::env::temp_dir().join(format!("nookrel-t131-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_761_100_000_000)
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
             ) VALUES (1, 'team-t131', 'T131 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             ) VALUES (?1, ?2, ?3, 'rest', 'usr-owner-131', 'usr-owner-131', 'T131 Plan', '{}', 'approved', 'hash-131', ?4, ?5, ?5)",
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
                'usr-owner-131', 'human', 'usr-owner-131', 'human',
                'hash-131', ?5, 'usr-owner-131', ?6,
                ?7, ?8, ?8, ?8
             )",
            params![&auid, &pluid, project_id, &puid, &st, dbk.as_deref(), now + 3_600_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed approval");
}

#[tokio::test]
async fn t131_tasks_comments_docs_approval_conflicts_and_agent_delivery_guard() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());

    let now = 1_761_100_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-131", "owner131").await;

    let proj = projects
        .create_blank_project(
            owner_id,
            "usr-owner-131",
            "req-p131",
            CreateProjectInput {
                name: "T131 Workspace".to_owned(),
                description: "Tasks & Docs external ops".to_owned(),
                icon: "folder".to_owned(),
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
        .expect("create project");

    // Agent 1: tasks + docs editor; Agent 2: tasks-only editor
    let agent1 = agents
        .create_agent(owner_id, "TaskDocBot", "Tasks and docs", now)
        .await
        .expect("agent1");
    agents
        .set_api_channels(agent1.id, true, false, now)
        .await
        .expect("enable rest1");

    let agent2 = agents
        .create_agent(owner_id, "TasksOnlyBot", "Tasks only", now)
        .await
        .expect("agent2");
    agents
        .set_api_channels(agent2.id, true, false, now)
        .await
        .expect("enable rest2");

    let pid = proj.id;
    let a1_uid = agent1.agent_uid.clone();
    let a2_uid = agent2.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout, granted_actions
             ) VALUES
             (?1, ?2, 'agent', 'editor', 0, 0, 0, 'tasks,docs'),
             (?1, ?3, 'agent', 'editor', 0, 0, 0, 'tasks')",
            params![pid, &a1_uid, &a2_uid],
        )?;
        Ok(())
    })
    .await
    .expect("grant memberships");

    let tok1 = creds
        .issue_agent_token(agent1.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("tok1");
    let tok2 = creds
        .issue_agent_token(agent2.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("tok2");

    let caller1 = ext
        .verify_rest_caller(&tok1.raw_token_once, Some("en"), "req-c1", Some(now))
        .await
        .expect("caller1");
    let caller2 = ext
        .verify_rest_caller(&tok2.raw_token_once, Some("en"), "req-c2", Some(now))
        .await
        .expect("caller2");

    // 1. Missing or rejected approval -> 403 APPROVAL_REQUIRED & ZERO writes!
    seed_approval(
        &pool,
        proj.id,
        &proj.project_uid,
        "pln-rej-131",
        "apr-rej-131",
        "rejected",
        Some("human"),
        now,
    )
    .await;
    let err_no_apr = ext
        .create_task(
            &caller1,
            "req-no-apr",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "Should Not Be Created".to_owned(),
                ..ExtCreateTaskInput::default()
            },
            Some(now + 10),
        )
        .await
        .expect_err("must reject missing approval");
    assert!(matches!(err_no_apr, ExternalOpsError::ApprovalRequired(_)));

    let err_rej_apr = ext
        .create_task(
            &caller1,
            "req-rej-apr",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "Rejected Approval Task".to_owned(),
                approval_uid: Some("apr-rej-131".to_owned()),
                ..ExtCreateTaskInput::default()
            },
            Some(now + 20),
        )
        .await
        .expect_err("must reject rejected approval");
    assert!(matches!(err_rej_apr, ExternalOpsError::ApprovalRequired(_)));

    let empty_tasks = ext
        .list_tasks(&caller1, &proj.project_uid, ExtListTasksQuery::default())
        .await
        .expect("list tasks");
    assert_eq!(
        empty_tasks.items.len(),
        0,
        "rejected/missing approval must produce ZERO writes"
    );

    // 2. Single-use human-approved `approval_uid`: first write succeeds & consumes approval, second fails!
    seed_approval(
        &pool,
        proj.id,
        &proj.project_uid,
        "pln-ok-131",
        "apr-ok-131",
        "approved",
        Some("human"),
        now,
    )
    .await;
    let task_human = ext
        .create_task(
            &caller1,
            "req-create-t1",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "Human-owned deliverable".to_owned(),
                description: "Initial desc".to_owned(),
                priority: Some("high".to_owned()),
                status: Some("todo".to_owned()),
                assignee_uid: Some("usr-owner-131".to_owned()),
                due_date: Some("2026-12-31".to_owned()),
                approval_uid: Some("apr-ok-131".to_owned()),
                preauth_uid: None,
            },
            Some(now + 30),
        )
        .await
        .expect("create task with human approval");
    assert_eq!(task_human.version, 1);
    assert_eq!(task_human.assignee_kind.as_deref(), Some("human"));

    // Replay of consumed approval_uid MUST fail!
    let replay_err = ext
        .create_task(
            &caller1,
            "req-replay-apr",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "Replay Should Fail".to_owned(),
                approval_uid: Some("apr-ok-131".to_owned()),
                ..ExtCreateTaskInput::default()
            },
            Some(now + 40),
        )
        .await
        .expect_err("consumed approval must not replay");
    assert!(matches!(replay_err, ExternalOpsError::ApprovalRequired(_)));

    // 3. Seed active pre-authorization for REST tasks & docs so subsequent ops flow cleanly
    let puid_pre = proj.project_uid.clone();
    let a1_pre = agent1.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json, max_per_run, max_cumulative,
                window_secs, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                'pre-t131', ?1, ?2, ?3, 'agent',
                '[\"rest\",\"mcp\"]', '[\"tasks\",\"docs\"]', 10, 50,
                86400, 'active', 'usr-owner-131', ?4, ?5, ?5
             )",
            params![pid, &puid_pre, &a1_pre, now + 3_600_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");

    // 4. Update task + stale expected_version -> 409 VERSION_CONFLICT (no overwrite!)
    let updated_t1 = ext
        .update_task(
            &caller1,
            "req-upd-t1",
            &proj.project_uid,
            &task_human.task_uid,
            ExtUpdateTaskInput {
                expected_version: 1,
                title: Some("Human-owned deliverable v2".to_owned()),
                status: Some("in_progress".to_owned()),
                preauth_uid: Some("pre-t131".to_owned()),
                ..ExtUpdateTaskInput::default()
            },
            Some(now + 50),
        )
        .await
        .expect("update t1");
    assert_eq!(updated_t1.version, 2);

    let stale_err = ext
        .update_task(
            &caller1,
            "req-upd-stale",
            &proj.project_uid,
            &task_human.task_uid,
            ExtUpdateTaskInput {
                expected_version: 1,
                title: Some("Stale Overwrite Attempt".to_owned()),
                preauth_uid: Some("pre-t131".to_owned()),
                ..ExtUpdateTaskInput::default()
            },
            Some(now + 60),
        )
        .await
        .expect_err("stale update must 409");
    let (st_vc, pl_vc) = stale_err.to_api_payload(Locale::En, "req-upd-stale");
    assert_eq!(st_vc, 409);
    assert_eq!(pl_vc.code, "VERSION_CONFLICT");
    assert_eq!(pl_vc.current_version, Some(2));
    let rb_t1 = ext
        .get_task(&caller1, &proj.project_uid, &task_human.task_uid)
        .await
        .expect("readback t1");
    assert_eq!(rb_t1.title, "Human-owned deliverable v2");

    // 5. Normal complete succeeds on human-assigned task; FAILS 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW on Agent-assigned task!
    let done_t1 = ext
        .complete_task(
            &caller1,
            "req-comp-t1",
            &proj.project_uid,
            &task_human.task_uid,
            ExtCompleteTaskInput {
                expected_version: 2,
                approval_uid: None,
                preauth_uid: Some("pre-t131".to_owned()),
            },
            Some(now + 70),
        )
        .await
        .expect("complete human task");
    assert_eq!(done_t1.status, "done");
    assert_eq!(done_t1.version, 3);

    let task_agent = ext
        .create_task(
            &caller1,
            "req-create-ta",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "Agent-assigned analysis".to_owned(),
                status: Some("in_progress".to_owned()),
                assignee_uid: Some(agent1.agent_uid.clone()),
                preauth_uid: Some("pre-t131".to_owned()),
                ..ExtCreateTaskInput::default()
            },
            Some(now + 80),
        )
        .await
        .expect("create agent task");
    assert_eq!(task_agent.assignee_kind.as_deref(), Some("agent"));

    let err_agent_comp = ext
        .complete_task(
            &caller1,
            "req-comp-agent",
            &proj.project_uid,
            &task_agent.task_uid,
            ExtCompleteTaskInput {
                expected_version: 1,
                approval_uid: None,
                preauth_uid: Some("pre-t131".to_owned()),
            },
            Some(now + 90),
        )
        .await
        .expect_err("agent task complete must be rejected");
    let (st_ac, pl_ac) = err_agent_comp.to_api_payload(Locale::En, "req-comp-agent");
    assert_eq!(st_ac, 409);
    assert_eq!(pl_ac.code, "AGENT_TASK_REQUIRES_DELIVERY_FLOW");
    let rb_ta = ext
        .get_task(&caller1, &proj.project_uid, &task_agent.task_uid)
        .await
        .expect("readback agent task");
    assert_eq!(rb_ta.status, "in_progress");
    assert_eq!(rb_ta.version, 1);

    // 6. Task comments create + list readback
    let cmt = ext
        .create_task_comment(
            &caller1,
            "req-cmt-1",
            &proj.project_uid,
            &task_agent.task_uid,
            ExtCreateCommentInput {
                body: "Progress note from REST agent".to_owned(),
                approval_uid: None,
                preauth_uid: Some("pre-t131".to_owned()),
            },
            Some(now + 100),
        )
        .await
        .expect("create comment");
    assert_eq!(cmt.author_kind, "agent");
    let cmts = ext
        .list_task_comments(
            &caller1,
            &proj.project_uid,
            &task_agent.task_uid,
            None,
            Some(10),
        )
        .await
        .expect("list comments");
    assert_eq!(cmts.items.len(), 1);
    assert_eq!(cmts.items[0].body, "Progress note from REST agent");

    // 7. Category grant check: Agent 2 (tasks-only) MUST be 403 Forbidden on docs!
    let err_no_docs = ext
        .list_docs(&caller2, &proj.project_uid, None, Some(10))
        .await
        .expect_err("tasks-only agent must be 403 on docs");
    assert!(matches!(err_no_docs, ExternalOpsError::Forbidden(_)));

    // 8. Doc create + block read + zero-write diff-preview + local-edit preserving untouched blocks + versions!
    let doc = ext
        .create_doc(
            &caller1,
            "req-doc-1",
            &proj.project_uid,
            ExtCreateDocInput {
                title: "Architecture Spec".to_owned(),
                blocks: vec![
                    ExtDocBlockInput {
                        block_uid: Some("blk-intro".to_owned()),
                        block_type: Some("heading".to_owned()),
                        attrs: Some(json!({"level": 1})),
                        plain_text: "Introduction".to_owned(),
                        ..ExtDocBlockInput::default()
                    },
                    ExtDocBlockInput {
                        block_uid: Some("blk-body".to_owned()),
                        block_type: Some("paragraph".to_owned()),
                        attrs: Some(json!({})),
                        plain_text: "Draft paragraph v1".to_owned(),
                        ..ExtDocBlockInput::default()
                    },
                    ExtDocBlockInput {
                        block_uid: Some("blk-footer".to_owned()),
                        block_type: Some("paragraph".to_owned()),
                        attrs: Some(json!({})),
                        plain_text: "Untouched legal footer".to_owned(),
                        ..ExtDocBlockInput::default()
                    },
                ],
                approval_uid: None,
                preauth_uid: Some("pre-t131".to_owned()),
            },
            Some(now + 110),
        )
        .await
        .expect("create doc");
    assert_eq!(doc.current_version, 1);
    assert_eq!(doc.blocks.len(), 3);
    let orig_intro_hash = doc.blocks[0].content_hash.clone();
    let orig_footer_hash = doc.blocks[2].content_hash.clone();

    let edit_ops = vec![
        ExtDocBlockEditOp {
            op: "update".to_owned(),
            block_uid: "blk-body".to_owned(),
            plain_text: Some("Finalized paragraph v2".to_owned()),
            ..ExtDocBlockEditOp::default()
        },
        ExtDocBlockEditOp {
            op: "insert_after".to_owned(),
            block_uid: "blk-body".to_owned(),
            new_block_uid: Some("blk-extra".to_owned()),
            block_type: Some("paragraph".to_owned()),
            plain_text: Some("Inserted section".to_owned()),
            ..ExtDocBlockEditOp::default()
        },
    ];

    // Zero-write diff preview
    let diff = ext
        .preview_doc_diff(
            &caller1,
            &proj.project_uid,
            &doc.doc_uid,
            ExtDocLocalEditInput {
                expected_version: 1,
                ops: edit_ops.clone(),
                approval_uid: None,
                preauth_uid: None,
            },
        )
        .await
        .expect("diff preview");
    assert_eq!(diff.base_version, 1);
    assert_eq!(diff.next_version, 2);
    assert_eq!(
        diff.untouched_block_uids,
        vec!["blk-intro".to_owned(), "blk-footer".to_owned()]
    );
    // Confirm diff preview performed ZERO writes
    let after_prev = ext
        .get_doc(&caller1, &proj.project_uid, &doc.doc_uid)
        .await
        .expect("doc after preview");
    assert_eq!(after_prev.current_version, 1);

    // Execute block-scoped local edit
    let edited = ext
        .local_edit_doc_blocks(
            &caller1,
            "req-doc-edit-1",
            &proj.project_uid,
            &doc.doc_uid,
            ExtDocLocalEditInput {
                expected_version: 1,
                ops: edit_ops.clone(),
                approval_uid: None,
                preauth_uid: Some("pre-t131".to_owned()),
            },
            Some(now + 120),
        )
        .await
        .expect("local edit");
    assert_eq!(edited.current_version, 2);
    assert_eq!(edited.blocks.len(), 4);
    assert_eq!(edited.blocks[0].block_uid, "blk-intro");
    assert_eq!(edited.blocks[0].content_hash, orig_intro_hash);
    assert_eq!(edited.blocks[0].updated_version, 1);
    assert_eq!(edited.blocks[1].block_uid, "blk-body");
    assert_eq!(edited.blocks[1].plain_text, "Finalized paragraph v2");
    assert_eq!(edited.blocks[1].updated_version, 2);
    assert_eq!(edited.blocks[2].block_uid, "blk-extra");
    assert_eq!(edited.blocks[3].block_uid, "blk-footer");
    assert_eq!(edited.blocks[3].content_hash, orig_footer_hash);
    assert_eq!(edited.blocks[3].updated_version, 1);

    // Stale expected_version on local_edit_doc_blocks -> 409 VERSION_CONFLICT (zero overwrite)
    let stale_doc = ext
        .local_edit_doc_blocks(
            &caller1,
            "req-doc-stale",
            &proj.project_uid,
            &doc.doc_uid,
            ExtDocLocalEditInput {
                expected_version: 1,
                ops: edit_ops,
                approval_uid: None,
                preauth_uid: Some("pre-t131".to_owned()),
            },
            Some(now + 130),
        )
        .await
        .expect_err("stale doc edit must 409");
    assert!(matches!(
        stale_doc,
        ExternalOpsError::VersionConflict { current_version: 2 }
    ));

    let versions = ext
        .list_doc_versions(&caller1, &proj.project_uid, &doc.doc_uid)
        .await
        .expect("doc versions");
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version_no, 2);
    assert_eq!(versions[1].version_no, 1);

    let _ = fs::remove_dir_all(&dir);
}
