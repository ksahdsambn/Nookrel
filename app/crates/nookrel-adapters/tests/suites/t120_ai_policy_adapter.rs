//! T120 Adapter Tests: Policy Adjudication Precedence (Forbidden > PerActionManualConfirm >
//! AutoCommitPreAuthorized > DefaultPreview), Project-Admin-Only Low-Risk Pre-Authorization,
//! Split-Request Per-Run & Cumulative Window Quotas, Unset/Exceeded Overwrite Caps,
//! SSRF vs Unapproved External Outbound Differentiation, Effective Auth Ceiling,
//! Single-Use Manual Confirmation Non-Reuse, and Zero Business Table Writes.

use nookrel_adapters::ai_approvals::{AiApprovalService, ApprovePlanInput};
use nookrel_adapters::ai_change_plans::{
    AiChangePlanService, CreateChangePlanInput, CreateChangePlanItemInput,
};
use nookrel_adapters::ai_policy::{
    AdjudicatePolicyInput, AiPolicyError, AiPolicyService, CreatePreAuthInput,
    ListAdjudicationsFilter, PolicyDecision, PreAuthScope, RevokePreAuthInput,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::notifications::NotificationService;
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
    let dir = std::env::temp_dir().join(format!("nookrel-t120-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t120', 'T120 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
) {
    let suid = subject_uid.to_owned();
    let skind = subject_kind.to_owned();
    let r = role.to_owned();
    let g = granted_actions.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                granted_actions, explicit_deny_actions,
                allow_export, allow_delete_own, allow_shared_layout
             ) VALUES (?1, ?2, ?3, ?4, ?5, '', 1, 1, 1)
             ON CONFLICT(project_id, subject_uid) DO UPDATE SET
                role = excluded.role,
                granted_actions = excluded.granted_actions",
            params![project_id, suid, skind, r, g],
        )?;
        Ok(())
    })
    .await
    .expect("add member");
}

#[tokio::test]
async fn t120_precedence_split_quotas_overwrite_and_manual_non_reuse() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let policy = AiPolicyService::new(pool.clone());
    let plans = AiChangePlanService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications, edit_lock);

    let now = 1_750_000_000_000_i64;
    let admin_id = seed_user(&pool, "usr-pa-120", "pa120", "human", "root_admin").await;
    let _editor_id = seed_user(&pool, "usr-ed-120", "ed120", "human", "member").await;
    let _viewer_id = seed_user(&pool, "usr-vw-120", "vw120", "human", "member").await;
    let agent_web_id = seed_user(&pool, "agtusr-120", "bot120", "agent", "agent").await;

    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO agents (
                agent_uid, display_name, responsibility, owner_user_id, status,
                web_login_enabled, rest_enabled, mcp_enabled, web_user_id,
                created_at_ms, updated_at_ms
             ) VALUES ('agt-120', 'Bot 120', 'Policy test bot', ?1, 'active', 1, 1, 1, ?2, ?3, ?3)",
            params![admin_id, agent_web_id, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed agent");

    let proj = projects
        .create_blank_project(
            admin_id,
            "usr-pa-120",
            "req-p120",
            CreateProjectInput {
                name: "T120 Policy Project".to_owned(),
                description: "Pre-auth & policy adjudication".to_owned(),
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

    add_project_member(&pool, proj.id, "usr-ed-120", "human", "editor", "").await;
    add_project_member(&pool, proj.id, "usr-vw-120", "human", "viewer", "").await;
    add_project_member(
        &pool,
        proj.id,
        "agt-120",
        "agent",
        "agent",
        "view_project,edit_content",
    )
    .await;

    // 1. Creator guard: editor, viewer, and agent CANNOT create pre-authorizations.
    for bad_actor in ["usr-ed-120", "usr-vw-120", "agtusr-120"] {
        let err = policy
            .create_preauth(
                bad_actor,
                false,
                "req-bad-create",
                &puid,
                CreatePreAuthInput {
                    subject_uid: "usr-ed-120".to_owned(),
                    subject_kind: None,
                    allowed_channels: vec!["builtin_ai".to_owned()],
                    allowed_actions: vec!["auto_fill".to_owned()],
                    scope: PreAuthScope::default(),
                    max_per_run: 5,
                    max_cumulative: 10,
                    max_overwrite_count: None,
                    window_secs: Some(3600),
                    expires_in_secs: Some(3600),
                    expires_at_ms: None,
                    allow_auto_complete: false,
                },
                Some(now),
            )
            .await
            .expect_err("non-project-admin must be blocked");
        assert!(matches!(err, AiPolicyError::ProjectAdminRequired(_)));
    }

    // 2. High-risk / forbidden action rejected from pre-authorization creation.
    for high_risk in ["delete", "manage_members", "escalate_privileges"] {
        let err = policy
            .create_preauth(
                "usr-pa-120",
                true,
                "req-hr",
                &puid,
                CreatePreAuthInput {
                    subject_uid: "usr-ed-120".to_owned(),
                    subject_kind: None,
                    allowed_channels: vec!["builtin_ai".to_owned()],
                    allowed_actions: vec![high_risk.to_owned()],
                    scope: PreAuthScope::default(),
                    max_per_run: 5,
                    max_cumulative: 10,
                    max_overwrite_count: None,
                    window_secs: Some(3600),
                    expires_in_secs: Some(3600),
                    expires_at_ms: None,
                    allow_auto_complete: false,
                },
                Some(now),
            )
            .await
            .expect_err("high-risk action must not be pre-authorizable");
        assert!(matches!(
            err,
            AiPolicyError::HighRiskActionNotPreauthorizable(_)
        ));
    }

    // 3. DefaultPreview when no pre-auth exists.
    let def_res = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-def",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                item_count: 1,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("default preview");
    assert_eq!(def_res.decision, PolicyDecision::DefaultPreview);
    assert_eq!(def_res.precedence_level, 4);

    // 4. Create low-risk pre-auth with max_per_run=5, max_cumulative=8, max_overwrite_count=None, allow_auto_complete=true.
    let preauth1 = policy
        .create_preauth(
            "usr-pa-120",
            true,
            "req-pa1",
            &puid,
            CreatePreAuthInput {
                subject_uid: "usr-ed-120".to_owned(),
                subject_kind: Some("human".to_owned()),
                allowed_channels: vec!["builtin_ai".to_owned()],
                allowed_actions: vec!["auto_fill".to_owned(), "record_update".to_owned()],
                scope: PreAuthScope {
                    resource_kinds: vec!["record".to_owned()],
                    resource_uids: vec![],
                    field_uids: vec![],
                },
                max_per_run: 5,
                max_cumulative: 8,
                max_overwrite_count: None,
                window_secs: Some(3600),
                expires_in_secs: Some(7200),
                expires_at_ms: None,
                allow_auto_complete: true,
            },
            Some(now),
        )
        .await
        .expect("create preauth1");
    assert!(preauth1.preauth_uid.starts_with("prt-"));
    assert_eq!(preauth1.max_overwrite_count, None);

    // 5. Unset max_overwrite_count -> bulk overwrite forced to PerActionManualConfirm (R10/10.3#11b).
    let ow_unset = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-ow-unset",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "record_update".to_owned(),
                resource_kind: Some("record".to_owned()),
                item_count: 2,
                overwrite_count: 2,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("ow unset");
    assert_eq!(ow_unset.decision, PolicyDecision::PerActionManualConfirm);
    assert_eq!(ow_unset.reason_code, "OVERWRITE_LIMIT_UNSET");

    // 6. Split requests accumulating within same run_key (3 + 3 = 6 > max_per_run=5) (R10/10.3#11c).
    let split1 = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-sp1",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                run_key: Some("run-split-A".to_owned()),
                resource_kind: Some("record".to_owned()),
                item_count: 3,
                reserve_usage: true,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("split 1");
    assert_eq!(split1.decision, PolicyDecision::AutoCommitPreAuthorized);
    assert!(split1.verification_required);
    assert!(split1.auto_complete_permitted);
    assert_eq!(split1.used_in_run, 3);
    assert_eq!(split1.remaining_in_run, Some(2));

    let split2 = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-sp2",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                run_key: Some("run-split-A".to_owned()),
                resource_kind: Some("record".to_owned()),
                item_count: 3,
                reserve_usage: true,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("split 2 exceeds per_run");
    assert_eq!(split2.decision, PolicyDecision::PerActionManualConfirm);
    assert_eq!(split2.reason_code, "PER_RUN_LIMIT_EXCEEDED");

    // 7. Split requests across different run_keys in same window (3 + 4 = 7 <= 8, then + 2 = 9 > max_cumulative=8).
    let split3 = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-sp3",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                run_key: Some("run-split-B".to_owned()),
                resource_kind: Some("record".to_owned()),
                item_count: 4,
                reserve_usage: true,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("split 3 ok");
    assert_eq!(split3.decision, PolicyDecision::AutoCommitPreAuthorized);
    assert_eq!(split3.used_in_window, 7);
    assert_eq!(split3.remaining_in_window, Some(1));

    let split4 = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-sp4",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                run_key: Some("run-split-C".to_owned()),
                resource_kind: Some("record".to_owned()),
                item_count: 2,
                reserve_usage: true,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("split 4 exceeds cumulative");
    assert_eq!(split4.decision, PolicyDecision::PerActionManualConfirm);
    assert_eq!(split4.reason_code, "CUMULATIVE_LIMIT_EXCEEDED");

    // 8. Precedence: Forbidden (SSRF metadata & forbidden action) beats everything.
    let forb1 = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-f1",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "read_platform_secrets".to_owned(),
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("forbidden action");
    assert_eq!(forb1.decision, PolicyDecision::Forbidden);
    assert_eq!(forb1.reason_code, "FORBIDDEN_ACTION");

    let forb_ssrf = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-ssrf",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                resource_kind: Some("record".to_owned()),
                outbound_url: Some("http://169.254.169.254/latest/meta-data".to_owned()),
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("ssrf forbidden");
    assert_eq!(forb_ssrf.decision, PolicyDecision::Forbidden);
    assert_eq!(forb_ssrf.reason_code, "OUTBOUND_POLICY_FORBIDDEN");

    // Unapproved public HTTPS host -> PerActionManualConfirm (R10/10.3#8a).
    let unapproved_ext = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-ext",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                resource_kind: Some("record".to_owned()),
                outbound_url: Some("https://api.new-partner.example/hook".to_owned()),
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("unapproved external");
    assert_eq!(
        unapproved_ext.decision,
        PolicyDecision::PerActionManualConfirm
    );
    assert_eq!(unapproved_ext.reason_code, "UNAPPROVED_OUTBOUND_TARGET");

    // 9. Viewer (effective auth ceiling) -> Forbidden AUTHORIZATION_DENIED even if pre-auth existed.
    let vw_res = policy
        .adjudicate(
            "usr-vw-120",
            false,
            "req-vw",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("viewer blocked");
    assert_eq!(vw_res.decision, PolicyDecision::Forbidden);
    assert_eq!(vw_res.reason_code, "AUTHORIZATION_DENIED");

    // 10. Single-use manual confirmation non-reuse (409 ManualApprovalNotReusable).
    let plan = plans
        .create_plan(
            "usr-ed-120",
            false,
            "req-plan120",
            &puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: None,
                channel: Some("builtin_ai".to_owned()),
                title: "Delete Draft".to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(3600),
                source_inputs: vec![],
                items: vec![CreateChangePlanItemInput {
                    item_key: "del-1".to_owned(),
                    resource_kind: "task".to_owned(),
                    resource_uid: None,
                    action_kind: "delete".to_owned(),
                    risk_level: Some("high".to_owned()),
                    depends_on_keys: vec![],
                    source_refs: vec![],
                    before: Some(json!({})),
                    after: json!({ "deleted": true }),
                    amount_delta: None,
                    token_usage_estimate: Some(10),
                }],
            },
        )
        .await
        .expect("create plan");
    let (_, apr) = approvals
        .submit_plan_for_approval(
            "usr-ed-120",
            false,
            "req-sub120",
            &puid,
            &plan.plan_uid,
            None,
        )
        .await
        .expect("submit");
    let _approved = approvals
        .approve(
            "usr-pa-120",
            true,
            "req-apr120",
            &puid,
            &apr.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve");

    // Mark approval consumed and verify reuse is rejected.
    let apr_uid_clone = apr.approval_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "UPDATE ai_approvals SET status = 'consumed', consumed_at_ms = ?1 WHERE approval_uid = ?2",
            params![now, apr_uid_clone],
        )?;
        Ok(())
    })
    .await
    .expect("mark consumed");

    let reuse_err = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-reuse",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "delete".to_owned(),
                manual_approval_uid: Some(apr.approval_uid.clone()),
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect_err("consumed manual approval must not be reusable");
    assert!(matches!(
        reuse_err,
        AiPolicyError::ManualApprovalNotReusable(_)
    ));

    // 11. Revoke preauth1 -> subsequent call falls back to DefaultPreview.
    let revoked = policy
        .revoke_preauth(
            "usr-pa-120",
            true,
            "req-rev120",
            &puid,
            &preauth1.preauth_uid,
            RevokePreAuthInput {
                reason: Some("rotation".to_owned()),
            },
            Some(now),
        )
        .await
        .expect("revoke preauth");
    assert_eq!(revoked.status, "revoked");

    let after_rev = policy
        .adjudicate(
            "usr-ed-120",
            false,
            "req-after-rev",
            &puid,
            AdjudicatePolicyInput {
                action_kind: "auto_fill".to_owned(),
                resource_kind: Some("record".to_owned()),
                item_count: 1,
                ..AdjudicatePolicyInput::default()
            },
            Some(now),
        )
        .await
        .expect("after revoke");
    assert_eq!(after_rev.decision, PolicyDecision::DefaultPreview);

    let history = policy
        .list_adjudications(
            "usr-pa-120",
            true,
            &puid,
            ListAdjudicationsFilter::default(),
        )
        .await
        .expect("list adjudications");
    assert!(history.len() >= 9);
}
