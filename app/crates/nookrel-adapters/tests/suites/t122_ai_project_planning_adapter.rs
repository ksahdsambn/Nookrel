//! T122 Adapter Tests: Built-in AI Project Planning, `can_create_project` Guard,
//! Zero-Write Preview, Partial Item Cancellation, Assignee Permission Check,
//! Partial-Failure Idempotent Retry (Zero Duplicates), Doc/Meeting-Minutes-to-Tasks
//! with `doc_links` Provenance, and Session-to-Tasks Extraction.

use nookrel_adapters::activity::ActivityService;
use nookrel_adapters::ai_approvals::{AiApprovalService, ApprovePlanInput};
use nookrel_adapters::ai_change_plans::AiChangePlanService;
use nookrel_adapters::ai_execution::{AiExecutionService, AiRunStatus, CreateRunInput};
use nookrel_adapters::ai_policy::AiPolicyService;
use nookrel_adapters::ai_project_planning::{
    AiProjectPlanningError, AiProjectPlanningService, CommitProjectPlanInput, DraftListInput,
    DraftTaskInput, PatchProjectPlanItemsInput, PreviewDocToTasksInput, PreviewProjectPlanInput,
    PreviewSessionToTasksInput, ProjectPlanItemToggle,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::{DocBlockInput, DocumentService};
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::notifications::NotificationService;
use rusqlite::params;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t122-adapter-{label}-{suffix}"));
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
    team_role: &str,
    can_create_project: bool,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let tr = team_role.to_owned();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t122', 'T122 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             VALUES (?1, 1, ?2, ?3, ?4)",
            params![id, tr, i64::from(can_create_project), now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t122_project_planning_cancel_assignee_retry_and_extractions() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let change_plans = AiChangePlanService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
    let policy = AiPolicyService::new(pool.clone());
    let execution = AiExecutionService::new(
        pool.clone(),
        approvals.clone(),
        policy,
        edit_lock,
        notifications,
        activity.clone(),
    );
    let planning = AiProjectPlanningService::new(pool.clone(), change_plans, activity);
    let docs = DocumentService::new(pool.clone());

    let creator_id = seed_user(&pool, "usr-creator-122", "creator122", "member", true).await;
    let _no_perm_id = seed_user(&pool, "usr-noperm-122", "noperm122", "member", false).await;
    let _outsider_id = seed_user(&pool, "usr-outsider-122", "outsider122", "member", false).await;

    // 1. Member without `can_create_project` is blocked (403 PROJECT_CREATE_FORBIDDEN).
    let err = planning
        .preview_project_plan(
            "usr-noperm-122",
            "req-noperm",
            PreviewProjectPlanInput {
                prompt: "Create Q3 launch project".to_owned(),
                ..PreviewProjectPlanInput::default()
            },
            None,
        )
        .await
        .expect_err("member without can_create_project must fail");
    assert!(matches!(
        err,
        AiProjectPlanningError::ProjectCreateForbidden(_)
    ));

    // 2. Unauthorized/out-of-scope assignee rejected with ZERO business writes!
    let bad_plan = planning
        .preview_project_plan(
            "usr-creator-122",
            "req-bad-asgn",
            PreviewProjectPlanInput {
                prompt: "Project with unauthorized assignee".to_owned(),
                project_name: Some("Bad Assignee Project".to_owned()),
                lists: Some(vec![DraftListInput {
                    item_key: Some("lst-main".to_owned()),
                    name: "Main".to_owned(),
                }]),
                tasks: Some(vec![DraftTaskInput {
                    item_key: Some("tsk-bad".to_owned()),
                    list_key: Some("lst-main".to_owned()),
                    title: "Assigned to outsider".to_owned(),
                    assignee_uid: Some("usr-outsider-122".to_owned()),
                    ..DraftTaskInput::default()
                }]),
                ..PreviewProjectPlanInput::default()
            },
            None,
        )
        .await
        .expect("preview bad assignee plan");

    let asgn_err = planning
        .commit_project_plan(
            "usr-creator-122",
            false,
            "req-bad-commit",
            &bad_plan.project_plan_uid,
            CommitProjectPlanInput {
                confirmed: true,
                ..CommitProjectPlanInput::default()
            },
            None,
        )
        .await
        .expect_err("out-of-scope assignee must be rejected");
    assert!(matches!(
        asgn_err,
        AiProjectPlanningError::AssigneeNotAuthorized(_)
    ));

    let proj_cnt_before: i64 = pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?))
        .await
        .expect("count projects");
    assert_eq!(
        proj_cnt_before, 0,
        "preview and rejected commit MUST create 0 projects"
    );

    // 3. Full NL preview -> cancel 1 task -> simulated partial failure -> idempotent retry (0 duplicates)!
    let plan = planning
        .preview_project_plan(
            "usr-creator-122",
            "req-prev-ok",
            PreviewProjectPlanInput {
                prompt: "规划 2026 Q4 产品上线与发布项目".to_owned(),
                project_name: Some("Q4 Launch".to_owned()),
                template_key: Some("software_dev".to_owned()),
                idempotency_key: Some("idem-q4-launch".to_owned()),
                ..PreviewProjectPlanInput::default()
            },
            None,
        )
        .await
        .expect("preview Q4 project");
    assert_eq!(plan.status, "preview");
    assert_eq!(plan.tasks_draft.len(), 3);

    // Cancel task 3 before commit.
    let patched = planning
        .patch_project_plan_items(
            "usr-creator-122",
            false,
            "req-patch",
            &plan.project_plan_uid,
            PatchProjectPlanItemsInput {
                toggles: vec![ProjectPlanItemToggle {
                    item_key: "tsk-3".to_owned(),
                    selected: false,
                }],
            },
            None,
        )
        .await
        .expect("cancel tsk-3");
    assert!(patched.valid_for_commit);
    assert_eq!(patched.canceled_items_count, 1);

    // Commit with simulated failure on tsk-2 -> partial_failed!
    let partial = planning
        .commit_project_plan(
            "usr-creator-122",
            false,
            "req-commit-1",
            &plan.project_plan_uid,
            CommitProjectPlanInput {
                idempotency_key: Some("idem-q4-launch".to_owned()),
                confirmed: true,
                simulate_fail_task_key: Some("tsk-2".to_owned()),
            },
            None,
        )
        .await
        .expect("partial commit");
    assert_eq!(partial.status, "partial_failed");
    let created_puid = partial
        .created_project_uid
        .clone()
        .expect("created project uid");
    assert_eq!(partial.created_resources.tasks_by_key.len(), 1);
    assert_eq!(partial.created_resources.failed_items, vec!["tsk-2"]);

    // Retry commit with SAME idempotency_key -> finishes tsk-2 ONLY, zero duplicate projects/lists/tasks!
    let committed = planning
        .commit_project_plan(
            "usr-creator-122",
            false,
            "req-commit-2",
            &plan.project_plan_uid,
            CommitProjectPlanInput {
                idempotency_key: Some("idem-q4-launch".to_owned()),
                confirmed: true,
                simulate_fail_task_key: None,
            },
            None,
        )
        .await
        .expect("retry commit succeeds");
    assert_eq!(committed.status, "committed");
    assert_eq!(
        committed.created_project_uid.as_deref(),
        Some(created_puid.as_str())
    );
    assert_eq!(committed.created_resources.tasks_by_key.len(), 2);

    // Duplicate replay after committed returns identical result & creates zero duplicates!
    let replay = planning
        .commit_project_plan(
            "usr-creator-122",
            false,
            "req-commit-3",
            &plan.project_plan_uid,
            CommitProjectPlanInput {
                idempotency_key: Some("idem-q4-launch".to_owned()),
                confirmed: true,
                simulate_fail_task_key: None,
            },
            None,
        )
        .await
        .expect("replay commit");
    assert_eq!(replay.created_project_uid, committed.created_project_uid);

    let (proj_cnt, list_cnt, task_cnt, creator_role): (i64, i64, i64, String) = pool
        .read(|conn| {
            let p: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?;
            let l: i64 = conn.query_row("SELECT COUNT(*) FROM task_lists", [], |r| r.get(0))?;
            let t: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?;
            let role: String = conn.query_row(
                "SELECT role FROM project_memberships WHERE subject_uid = 'usr-creator-122' LIMIT 1",
                [],
                |r| r.get(0),
            )?;
            Ok((p, l, t, role))
        })
        .await
        .expect("verify db counts");
    assert_eq!(proj_cnt, 1, "zero duplicate projects");
    assert_eq!(list_cnt, 2, "zero duplicate task lists");
    assert_eq!(
        task_cnt, 2,
        "only 2 non-canceled tasks created, zero duplicates"
    );
    assert_eq!(
        creator_role, "project_admin",
        "initiator becomes project_admin"
    );

    // 4. Document/Meeting-Minutes -> Tasks preview preserves source refs & writes `doc_links` on commit!
    let doc = docs
        .create_document(
            &created_puid,
            creator_id,
            "usr-creator-122",
            "Weekly Sync Minutes",
            vec![DocBlockInput {
                block_uid: Some("blk-1".to_owned()),
                block_type: "paragraph".to_owned(),
                attrs: serde_json::json!({}),
                content: serde_json::json!([
                    { "type": "text", "text": "- Prepare launch checklist\n- Verify backup drill" }
                ]),
            }],
            wall_now_ms(),
        )
        .await
        .expect("create meeting doc");

    let doc_preview = planning
        .preview_doc_to_tasks(
            "usr-creator-122",
            false,
            "req-d2t",
            &created_puid,
            &doc.doc_uid,
            PreviewDocToTasksInput::default(),
        )
        .await
        .expect("preview doc to tasks");
    assert_eq!(doc_preview.items.len(), 2);
    assert_eq!(
        doc_preview.items[0].source_refs[0]["resource_uid"],
        doc.doc_uid
    );
    assert_eq!(doc_preview.items[0].source_refs[0]["block_uid"], "blk-1");

    // Approve & execute doc-to-tasks plan -> creates 2 tasks AND writes 2 `doc_links`!
    let (_, apr_d2t) = approvals
        .submit_plan_for_approval(
            "usr-creator-122",
            false,
            "req-sub-d2t",
            &created_puid,
            &doc_preview.plan.plan_uid,
            None,
        )
        .await
        .expect("submit d2t");
    let approved_d2t = approvals
        .approve(
            "usr-creator-122",
            false,
            "req-apr-d2t",
            &created_puid,
            &apr_d2t.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve d2t");
    let run_d2t = execution
        .create_and_execute_run(
            "usr-creator-122",
            false,
            "req-run-d2t",
            &created_puid,
            CreateRunInput {
                plan_uid: doc_preview.plan.plan_uid.clone(),
                approval_uid: Some(approved_d2t.approval_uid.clone()),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("execute d2t");
    assert_eq!(run_d2t.status, AiRunStatus::Succeeded);

    let link_cnt: i64 = pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM doc_links WHERE target_type = 'task' AND source_block_uid = 'blk-1'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .expect("count doc_links");
    assert_eq!(
        link_cnt, 2,
        "doc-to-tasks execution MUST persist doc_links provenance"
    );

    // 5. Session -> Tasks preview preserves `session_uid` and `message_uid`!
    let now = wall_now_ms();
    let puid_ses = created_puid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_sessions (
                session_uid, owner_uid, project_uid, title, visibility, status, created_at_ms, updated_at_ms
             ) VALUES ('ses-122-1', 'usr-creator-122', ?1, 'Launch Brainstorm', 'private', 'active', ?2, ?2)",
            params![puid_ses, now],
        )?;
        conn.execute(
            "INSERT INTO ai_messages (
                message_uid, session_uid, role, content, created_at_ms
             ) VALUES ('msg-122-1', 'ses-122-1', 'assistant', '- Draft release blog post\n- Notify support team', ?1)",
            params![now],
        )?;
        Ok(())
    })
    .await
    .expect("seed ai session");

    let ses_preview = planning
        .preview_session_to_tasks(
            "usr-creator-122",
            false,
            "req-s2t",
            &created_puid,
            "ses-122-1",
            PreviewSessionToTasksInput::default(),
        )
        .await
        .expect("preview session to tasks");
    assert_eq!(ses_preview.items.len(), 2);
    assert_eq!(
        ses_preview.items[0].source_refs[0]["resource_uid"],
        "ses-122-1"
    );
    assert_eq!(
        ses_preview.items[0].source_refs[0]["message_uid"],
        "msg-122-1"
    );
}
