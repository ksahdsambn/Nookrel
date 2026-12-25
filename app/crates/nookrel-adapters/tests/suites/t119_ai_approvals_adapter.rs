//! T119 Adapter Tests: AI Write Approval Engine, Write-Lock Non-Holding & Re-Acquire,
//! Source/Plan/Permission Change Blocking, Human Self-Approval vs Agent Block,
//! Expiry, Reject/Revoke, Deliverable Review Separation, Notifications, and MineView Aggregation.

use nookrel_adapters::ai_approvals::{
    AiApprovalError, AiApprovalService, ApprovePlanInput, ListProjectApprovalsFilter,
    RejectApprovalInput, RevokeApprovalInput,
};
use nookrel_adapters::ai_change_plans::{
    AiChangePlanService, CreateChangePlanInput, CreateChangePlanItemInput, SourceInputRef,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::{DocumentService, doc_resource_key};
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::mine::MineService;
use nookrel_adapters::notifications::NotificationService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::{Map, json};
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t119-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    crate::test_support::TempDirGuard::from_existing(dir)
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_700_000_000_000)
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
             ) VALUES (1, 'team-t119', 'T119 Team', ?1, 'init-hash', 'rec-hash', 0)",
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

async fn add_project_member(
    pool: &Arc<DbPool>,
    project_id: i64,
    subject_uid: &str,
    subject_kind: &str,
    role: &str,
    granted_actions: &str,
    explicit_deny: &str,
) {
    let suid = subject_uid.to_owned();
    let skind = subject_kind.to_owned();
    let r = role.to_owned();
    let g = granted_actions.to_owned();
    let d = explicit_deny.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                granted_actions, explicit_deny_actions,
                allow_export, allow_delete_own, allow_shared_layout
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1, 1)
             ON CONFLICT(project_id, subject_uid) DO UPDATE SET
                role = excluded.role,
                granted_actions = excluded.granted_actions,
                explicit_deny_actions = excluded.explicit_deny_actions",
            params![project_id, suid, skind, r, g, d],
        )?;
        Ok(())
    })
    .await
    .expect("add project member");
}

#[tokio::test]
async fn t119_approval_lifecycle_locks_conflicts_permissions_and_mine() {
    let dir = temp_dir("lifecycle");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let docs = DocumentService::new(pool.clone());
    let plans = AiChangePlanService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
    let mine = MineService::new(pool.clone());

    let now = wall_now_ms();
    let admin_id = seed_user(&pool, "usr-admin-119", "admin119", "human", "root_admin").await;
    let editor_id = seed_user(&pool, "usr-editor-119", "editor119", "human", "member").await;
    let viewer_id = seed_user(&pool, "usr-viewer-119", "viewer119", "human", "member").await;
    let agent_web_id = seed_user(&pool, "agtusr-bot-119", "bot119", "agent", "agent").await;

    // Seed an agents row linked to the Browser Agent web user.
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO agents (
                agent_uid, display_name, responsibility, owner_user_id, status,
                web_login_enabled, rest_enabled, mcp_enabled, web_user_id,
                created_at_ms, updated_at_ms
             ) VALUES ('agt-bot-119', 'Bot 119', 'Browser Agent test', ?1, 'active', 1, 0, 0, ?2, ?3, ?3)",
            params![admin_id, agent_web_id, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed agent");

    let proj = projects
        .create_blank_project(
            admin_id,
            "usr-admin-119",
            "req-proj-119",
            CreateProjectInput {
                name: "T119 Approval Project".to_owned(),
                description: "Approval engine tests".to_owned(),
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

    add_project_member(&pool, proj.id, "usr-editor-119", "human", "editor", "", "").await;
    add_project_member(&pool, proj.id, "usr-viewer-119", "human", "viewer", "", "").await;
    add_project_member(
        &pool,
        proj.id,
        "agt-bot-119",
        "agent",
        "agent",
        "view_project,edit_content",
        "",
    )
    .await;

    // Create a target doc for write-lock contention testing.
    let doc = docs
        .create_document(&puid, editor_id, "usr-editor-119", "Spec Doc", vec![], now)
        .await
        .expect("create doc");
    let doc_key = doc_resource_key(&doc.doc_uid);

    // -------------------------------------------------------------------------
    // 1. Human creates & submits own built-in AI plan -> notification + MineView
    //    -> ZERO edit_leases during pending -> User B locks -> approve blocked ->
    //    User B releases -> human self-approves -> succeeds & leases released!
    // -------------------------------------------------------------------------
    let plan_doc = plans
        .create_plan(
            "usr-editor-119",
            false,
            "req-p1",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: None,
                channel: Some("builtin_ai".to_owned()),
                title: "Update Spec Doc".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(1800),
                source_inputs: vec![],
                items: vec![CreateChangePlanItemInput {
                    item_key: "doc-update".to_owned(),
                    resource_kind: "doc".to_owned(),
                    resource_uid: Some(doc.doc_uid.clone()),
                    action_kind: "update".to_owned(),
                    risk_level: Some("normal".to_owned()),
                    depends_on_keys: vec![],
                    source_refs: vec![],
                    before: Some(json!({ "title": "Spec Doc" })),
                    after: json!({ "title": "Spec Doc v2" }),
                    amount_delta: None,
                    token_usage_estimate: Some(100),
                }],
            },
        )
        .await
        .expect("create doc plan");

    let (sub_plan, apr1) = approvals
        .submit_plan_for_approval(
            "usr-editor-119",
            false,
            "req-sub1",
            &puid,
            &plan_doc.plan_uid,
            None,
        )
        .await
        .expect("submit plan");
    assert_eq!(sub_plan.status, "pending_approval");
    assert_eq!(apr1.status, "pending");
    assert!(apr1.approval_uid.starts_with("apr-"));

    // Verify ZERO edit leases held while pending (R10/10.3#12b).
    let lease_count: i64 = pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM edit_leases", [], |r| r.get(0))?))
        .await
        .expect("count edit_leases");
    assert_eq!(lease_count, 0, "no edit lease may be held while pending");

    // Verify in-app notification delivered even to self (`notify_allow_self`).
    let editor_inbox = notifications
        .list_inbox("usr-editor-119")
        .await
        .expect("editor inbox");
    assert!(
        editor_inbox
            .notifications
            .iter()
            .any(|n| n.kind == "ai_pending_approval" && n.resource_uid == apr1.approval_uid),
        "expected ai_pending_approval notification"
    );

    // Verify MineView shows pending approval for editor & admin, NOT viewer or agent.
    let editor_mine = mine
        .get_workspace(editor_id, "usr-editor-119", 7, wall_now_ms())
        .await
        .expect("editor mine");
    assert_eq!(editor_mine.counts.pending_approvals, 1);
    assert_eq!(
        editor_mine.pending_approvals[0].approval_uid,
        apr1.approval_uid
    );

    let viewer_mine = mine
        .get_workspace(viewer_id, "usr-viewer-119", 7, wall_now_ms())
        .await
        .expect("viewer mine");
    assert_eq!(viewer_mine.counts.pending_approvals, 0);
    assert!(viewer_mine.pending_approvals.is_empty());

    let agent_mine = mine
        .get_workspace(agent_web_id, "agtusr-bot-119", 7, wall_now_ms())
        .await
        .expect("agent mine");
    assert_eq!(agent_mine.counts.pending_approvals, 0);
    assert!(agent_mine.pending_approvals.is_empty());

    // Viewer cannot approve or reject -> ApproverWritePermissionRequired.
    let err = approvals
        .approve(
            "usr-viewer-119",
            false,
            "req-v-apr",
            &puid,
            &apr1.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect_err("viewer approve must fail");
    assert!(matches!(
        err,
        AiApprovalError::ApproverWritePermissionRequired(_)
    ));

    // Agent cannot approve -> AgentSelfApprovalForbidden.
    let err = approvals
        .approve(
            "agtusr-bot-119",
            false,
            "req-ag-apr",
            &puid,
            &apr1.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect_err("agent approve must fail");
    assert!(matches!(
        err,
        AiApprovalError::AgentSelfApprovalForbidden(_)
    ));

    // While pending, another human (admin) CAN acquire edit lease on the target doc (R10/10.3#12b).
    let lease_b = edit_lock
        .acquire_lease(&doc_key, "usr-admin-119", "human", 60_000, wall_now_ms())
        .await
        .expect("user B can acquire lease while approval is pending");

    // Editor tries to approve while admin holds lease -> ResourceLocked (R10/10.3#12c).
    let err = approvals
        .approve(
            "usr-editor-119",
            false,
            "req-locked",
            &puid,
            &apr1.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect_err("approve while locked must fail");
    assert!(matches!(err, AiApprovalError::ResourceLocked { .. }));

    // Admin releases lease without modifying the doc -> editor self-approves own built-in AI plan!
    edit_lock
        .release_lease(&doc_key, &lease_b.lease_token)
        .await
        .expect("release lease");
    let approved1 = approvals
        .approve(
            "usr-editor-119",
            false,
            "req-apr-ok",
            &puid,
            &apr1.approval_uid,
            ApprovePlanInput {
                expected_plan_hash: Some(apr1.bound_plan_hash.clone()),
                note: Some("verified".to_owned()),
            },
            None,
        )
        .await
        .expect("editor approves own built-in AI plan");
    assert_eq!(approved1.status, "approved");
    assert!(approved1.lock_verified_at_ms.is_some());
    assert_eq!(approved1.verified_resource_keys, vec![doc_key.clone()]);

    // Temporary verification leases MUST be released after approve.
    let lease_after = edit_lock
        .inspect_lease(&doc_key, wall_now_ms())
        .await
        .expect("inspect lease");
    assert!(lease_after.is_none());

    // Commit gate passes for write_approval, blocks deliverable_review without altering approval (R10/10.3#12d).
    let verified = approvals
        .verify_approval_for_commit(
            &puid,
            &apr1.approval_uid,
            &plan_doc.plan_uid,
            "write_approval",
            None,
        )
        .await
        .expect("commit verify write_approval");
    assert_eq!(verified.status, "approved");

    let dr_err = approvals
        .verify_approval_for_commit(
            &puid,
            &apr1.approval_uid,
            &plan_doc.plan_uid,
            "deliverable_review",
            None,
        )
        .await
        .expect_err("deliverable_review must not substitute for write_approval");
    assert!(matches!(
        dr_err,
        AiApprovalError::DeliverableReviewNotWriteApproval(_)
    ));

    // Confirm deliverable_review rejection did NOT alter the approved write approval.
    let still_approved = approvals
        .get_approval("usr-editor-119", false, &puid, &apr1.approval_uid, None)
        .await
        .expect("get approval");
    assert_eq!(still_approved.status, "approved");

    // Revoking an approved (unconsumed) approval blocks commit verification.
    let revoked1 = approvals
        .revoke(
            "usr-editor-119",
            false,
            "req-rev1",
            &puid,
            &apr1.approval_uid,
            RevokeApprovalInput {
                reason: Some("changed mind".to_owned()),
            },
            None,
        )
        .await
        .expect("revoke approved");
    assert_eq!(revoked1.status, "revoked");
    let post_rev = approvals
        .verify_approval_for_commit(
            &puid,
            &apr1.approval_uid,
            &plan_doc.plan_uid,
            "write_approval",
            None,
        )
        .await
        .expect_err("revoked approval cannot commit");
    assert!(matches!(post_rev, AiApprovalError::AlreadyDecided { .. }));

    // -------------------------------------------------------------------------
    // 2. R15/15.2#5b: $10+$20+$40=$70 -> edit $40->$45 while pending -> approve blocked
    //    -> repreview $75 (supersedes old approval) -> re-submit -> approve succeeds!
    // -------------------------------------------------------------------------
    let tbl = tables
        .create_table(
            &puid,
            "Devices",
            "Monthly fees",
            Some(vec![
                CreateFieldInput {
                    name: "device_name".to_owned(),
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
                    name: "monthly_fee".to_owned(),
                    field_type: "integer".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: true,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-editor-119",
        )
        .await
        .expect("create table");
    let name_fid = tbl
        .fields
        .iter()
        .find(|f| f.name == "device_name")
        .unwrap()
        .field_uid
        .clone();
    let fee_fid = tbl
        .fields
        .iter()
        .find(|f| f.name == "monthly_fee")
        .unwrap()
        .field_uid
        .clone();

    let mut rec_uids = Vec::new();
    for (idx, fee) in [(1, 10), (2, 20), (3, 40)] {
        let mut vals = Map::new();
        vals.insert(name_fid.clone(), json!(format!("Dev {idx}")));
        vals.insert(fee_fid.clone(), json!(fee));
        let rec = tables
            .create_record(&puid, &tbl.table_uid, vals, None, "usr-editor-119")
            .await
            .expect("create rec");
        rec_uids.push(rec.record_uid);
    }

    let plan70 = plans
        .create_plan(
            "usr-editor-119",
            false,
            "req-p70",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: None,
                channel: Some("builtin_ai".to_owned()),
                title: "Device Fee Report".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(1800),
                source_inputs: rec_uids
                    .iter()
                    .map(|u| SourceInputRef {
                        resource_kind: "record".to_owned(),
                        resource_uid: u.clone(),
                    })
                    .collect(),
                items: vec![CreateChangePlanItemInput {
                    item_key: "report".to_owned(),
                    resource_kind: "doc".to_owned(),
                    resource_uid: None,
                    action_kind: "create".to_owned(),
                    risk_level: Some("normal".to_owned()),
                    depends_on_keys: vec![],
                    source_refs: vec![],
                    before: Some(json!({})),
                    after: json!({ "title": "Report", "total_amount": 70.0 }),
                    amount_delta: None,
                    token_usage_estimate: Some(150),
                }],
            },
        )
        .await
        .expect("create $70 plan");
    assert_eq!(plan70.impact_summary.total_amount, 70.0);

    let (_, apr70) = approvals
        .submit_plan_for_approval(
            "usr-editor-119",
            false,
            "req-sub70",
            &puid,
            &plan70.plan_uid,
            None,
        )
        .await
        .expect("submit $70 plan");

    // Edit record 3 from 40 -> 45 while pending.
    let mut patch = Map::new();
    patch.insert(fee_fid.clone(), json!(45));
    tables
        .update_record(
            &puid,
            &tbl.table_uid,
            &rec_uids[2],
            patch,
            Some(1),
            None,
            None,
            "usr-editor-119",
        )
        .await
        .expect("update rec3 to 45");

    // Approve MUST be blocked with VersionConflict.
    let conf_err = approvals
        .approve(
            "usr-editor-119",
            false,
            "req-apr70-fail",
            &puid,
            &apr70.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect_err("source update must block approve");
    assert!(matches!(conf_err, AiApprovalError::VersionConflict { .. }));

    // Repreview recalculates $75 and supersedes apr70.
    let plan75 = plans
        .repreview_plan(
            "usr-editor-119",
            false,
            "req-rep75",
            &puid,
            &plan70.plan_uid,
        )
        .await
        .expect("repreview $75");
    assert_eq!(plan75.impact_summary.total_amount, 75.0);

    let old_apr_err = approvals
        .approve(
            "usr-editor-119",
            false,
            "req-old-apr",
            &puid,
            &apr70.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect_err("superseded approval cannot be approved");
    assert!(matches!(
        old_apr_err,
        AiApprovalError::AlreadyDecided {
            current_status,
            ..
        } if current_status == "superseded"
    ));

    // Re-submit & approve $75 plan succeeds!
    let (_, apr75) = approvals
        .submit_plan_for_approval(
            "usr-editor-119",
            false,
            "req-sub75",
            &puid,
            &plan75.plan_uid,
            None,
        )
        .await
        .expect("re-submit $75");
    let approved75 = approvals
        .approve(
            "usr-editor-119",
            false,
            "req-apr75",
            &puid,
            &apr75.approval_uid,
            ApprovePlanInput {
                expected_plan_hash: Some(apr75.bound_plan_hash.clone()),
                note: None,
            },
            None,
        )
        .await
        .expect("approve $75");
    assert_eq!(approved75.status, "approved");
    assert_eq!(approved75.total_amount, 75.0);

    // -------------------------------------------------------------------------
    // 3. Browser Agent proposes plan -> self-approve blocked -> admin rejects
    // -------------------------------------------------------------------------
    let agent_plan = plans
        .create_plan(
            "agtusr-bot-119",
            false,
            "req-ag-p",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: Some("agt-bot-119".to_owned()),
                channel: Some("browser_agent".to_owned()),
                title: "Agent Proposed Update".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(1800),
                source_inputs: vec![],
                items: vec![CreateChangePlanItemInput {
                    item_key: "ag-1".to_owned(),
                    resource_kind: "task".to_owned(),
                    resource_uid: None,
                    action_kind: "create".to_owned(),
                    risk_level: Some("normal".to_owned()),
                    depends_on_keys: vec![],
                    source_refs: vec![],
                    before: Some(json!({})),
                    after: json!({ "title": "Bot task" }),
                    amount_delta: None,
                    token_usage_estimate: Some(50),
                }],
            },
        )
        .await
        .expect("browser agent creates plan");
    let (_, apr_ag) = approvals
        .submit_plan_for_approval(
            "agtusr-bot-119",
            false,
            "req-ag-sub",
            &puid,
            &agent_plan.plan_uid,
            None,
        )
        .await
        .expect("browser agent submits plan");

    let self_err = approvals
        .approve(
            "agtusr-bot-119",
            false,
            "req-ag-self",
            &puid,
            &apr_ag.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect_err("agent self-approval MUST be blocked");
    assert!(matches!(
        self_err,
        AiApprovalError::AgentSelfApprovalForbidden(_)
    ));

    let rejected = approvals
        .reject(
            "usr-admin-119",
            true,
            "req-ag-rej",
            &puid,
            &apr_ag.approval_uid,
            RejectApprovalInput {
                reason: Some("not needed".to_owned()),
            },
            None,
        )
        .await
        .expect("admin rejects agent plan");
    assert_eq!(rejected.status, "rejected");

    let proj_aprs = approvals
        .list_project_approvals(
            "usr-admin-119",
            true,
            &puid,
            ListProjectApprovalsFilter::default(),
            None,
        )
        .await
        .expect("list project approvals");
    assert!(proj_aprs.len() >= 4);
}
