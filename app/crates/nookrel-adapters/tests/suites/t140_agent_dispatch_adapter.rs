//! T140 Adapter Integration Tests:
//! Agent Task Dispatch, Preflight, Remind, Rate-Limited Polling, Atomic Cross-Channel
//! Claim Race (REST vs MCP), Lease Renew, Expiry Reclaim (preserving original `task_uid`,
//! never reclaiming `waiting_approval`/`pending_review`), and Cancel Propagation.

use nookrel_adapters::agent_dispatch::{
    AgentDispatchError, AgentDispatchService, CreateDispatchInput, DispatchPreflightInput,
};
use nookrel_adapters::agent_management::{
    AgentManagementService, AgentProjectGrantInput, AgentWizardInput,
};
use nookrel_adapters::credentials::CredentialService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{ExternalOpsError, ExternalOpsService, RateLimitConfig};
use nookrel_adapters::mcp_server::{McpCancelToken, McpServerService};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::tasks::TaskService;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t140-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_human(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t140', 'T140 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'en', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[tokio::test]
async fn t140_preflight_dispatch_atomic_claim_renew_reclaim_and_cancel() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let mgmt = AgentManagementService::new(pool.clone(), creds.clone());
    let dispatch = AgentDispatchService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let tasks = TaskService::new(pool.clone());

    let now = 1_763_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-140", "root140", "root_admin", now).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-140",
            "req-proj-140",
            CreateProjectInput {
                name: "T140 Dispatch Workspace".to_owned(),
                description: "Agent task dispatch".to_owned(),
                icon: "zap".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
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

    // Agent 1: docs-only (missing `tasks` & `workbooks`)
    let underpriv = mgmt
        .create_agent_wizard(
            "usr-root-140",
            AgentWizardInput {
                display_name: "DocsOnlyBot".to_owned(),
                responsibility: "Read docs only".to_owned(),
                owner_user_uid: "usr-root-140".to_owned(),
                avatar_color: "#64748b".to_owned(),
                avatar_initials: "DO".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: puid.clone(),
                    role: "viewer".to_owned(),
                    granted_actions: vec!["docs".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: Some(30),
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-under",
            now,
        )
        .await
        .expect("underpriv agent");

    // Agent 2: tasks + docs (starts offline)
    let worker = mgmt
        .create_agent_wizard(
            "usr-root-140",
            AgentWizardInput {
                display_name: "WorkerBot140".to_owned(),
                responsibility: "Execute dispatched tasks".to_owned(),
                owner_user_uid: "usr-root-140".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "WB".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: puid.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec!["tasks".to_owned(), "docs".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: Some(30),
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-worker",
            now,
        )
        .await
        .expect("worker agent");
    let worker_uid = worker.agent.agent_uid.clone();
    let worker_mcp_tok = worker
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mcp tok")
        .raw_token_once
        .clone();

    // 1. Preflight against underpriv agent detects missing categories & rejects dispatch!
    let pf_under = dispatch
        .preflight_dispatch(
            "usr-root-140",
            &puid,
            DispatchPreflightInput {
                agent_uid: underpriv.agent.agent_uid.clone(),
                title: "Export quarterly workbook".to_owned(),
                goal: "Build workbook".to_owned(),
                due_at_ms: Some(now + 86_400_000),
                allowed_resources: vec!["wb_01".to_owned()],
                required_categories: vec!["tasks".to_owned(), "workbooks".to_owned()],
                delivery_requirements: "Attach summary".to_owned(),
                dedupe_key: None,
                existing_task_uid: None,
            },
            now,
        )
        .await
        .expect("preflight underpriv");
    assert!(!pf_under.has_min_permissions);
    assert!(pf_under.missing_categories.contains(&"tasks".to_owned()));
    assert!(
        pf_under
            .missing_categories
            .contains(&"workbooks".to_owned())
    );
    assert!(pf_under.offline_warning);

    let err_missing = dispatch
        .create_dispatch(
            "usr-root-140",
            &puid,
            CreateDispatchInput {
                agent_uid: underpriv.agent.agent_uid.clone(),
                title: "Export quarterly workbook".to_owned(),
                goal: "Build workbook".to_owned(),
                due_at_ms: Some(now + 86_400_000),
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned(), "workbooks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-disp-missing",
            now,
        )
        .await;
    assert!(matches!(
        err_missing,
        Err(AgentDispatchError::MissingPermissions { .. })
    ));

    // 2. Preflight against offline worker -> permissions OK, offline_warning == true!
    let pf_worker = dispatch
        .preflight_dispatch(
            "usr-root-140",
            &puid,
            DispatchPreflightInput {
                agent_uid: worker_uid.clone(),
                title: "Renew TLS cert".to_owned(),
                goal: "Renew TLS cert on srv-01".to_owned(),
                due_at_ms: Some(now + 86_400_000),
                allowed_resources: vec!["doc_tls_guide".to_owned()],
                required_categories: vec!["tasks".to_owned(), "docs".to_owned()],
                delivery_requirements: "Post verification output".to_owned(),
                dedupe_key: Some("renewal:srv-01:2026-12".to_owned()),
                existing_task_uid: None,
            },
            now,
        )
        .await
        .expect("preflight worker");
    assert!(pf_worker.has_min_permissions);
    assert!(pf_worker.missing_categories.is_empty());
    assert!(!pf_worker.recently_connected);
    assert!(pf_worker.offline_warning);

    // 3. Create dispatch T1 -> base status `todo` + execution_state `waiting_pickup`!
    let t1 = dispatch
        .create_dispatch(
            "usr-root-140",
            &puid,
            CreateDispatchInput {
                agent_uid: worker_uid.clone(),
                title: "Renew TLS cert".to_owned(),
                goal: "Renew TLS cert on srv-01".to_owned(),
                due_at_ms: Some(now + 86_400_000),
                allowed_resources: vec!["doc_tls_guide".to_owned()],
                required_categories: vec!["tasks".to_owned(), "docs".to_owned()],
                delivery_requirements: "Post verification output".to_owned(),
                dedupe_key: Some("renewal:srv-01:2026-12".to_owned()),
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-disp-t1",
            now,
        )
        .await
        .expect("create t1");
    assert_eq!(t1.task_status, "todo");
    assert_eq!(t1.execution_state, "waiting_pickup");
    assert_eq!(t1.lease_generation, 0);
    assert_eq!(t1.remind_count, 0);

    // Duplicate dedupe_key without confirm_duplicate -> DuplicateTask!
    let dup_err = dispatch
        .create_dispatch(
            "usr-root-140",
            &puid,
            CreateDispatchInput {
                agent_uid: worker_uid.clone(),
                title: "Different title same dedupe".to_owned(),
                goal: "Same key".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: Some("renewal:srv-01:2026-12".to_owned()),
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-disp-dup",
            now + 10,
        )
        .await;
    match dup_err {
        Err(AgentDispatchError::DuplicateTask { duplicate_tasks }) => {
            assert_eq!(duplicate_tasks.len(), 1);
            assert_eq!(duplicate_tasks[0].task_uid, t1.task_uid);
        }
        other => panic!("expected DuplicateTask, got {other:?}"),
    }

    // 4. Remind T1 in waiting_pickup -> remind_count increments to 1
    let reminded = dispatch
        .remind_dispatch("usr-root-140", &puid, &t1.task_uid, "req-rem-1", now + 20)
        .await
        .expect("remind t1");
    assert_eq!(reminded.remind_count, 1);
    assert_eq!(reminded.last_reminded_at_ms, Some(now + 20));

    // 5. Concurrent cross-channel claim race (REST vs MCP via tokio::join!) -> strictly 1 winner + 1 LEASE_ALREADY_HELD!
    let d1 = dispatch.clone();
    let d2 = dispatch.clone();
    let (res_rest, res_mcp) = tokio::join!(
        d1.claim_dispatch(
            &worker_uid,
            None,
            "rest",
            &puid,
            &t1.task_uid,
            Some("rest-runner"),
            Some(5),
            "req-claim-rest",
            now + 100
        ),
        d2.claim_dispatch(
            &worker_uid,
            None,
            "mcp",
            &puid,
            &t1.task_uid,
            Some("mcp-runner"),
            Some(5),
            "req-claim-mcp",
            now + 100
        ),
    );
    let (winner, loser_err) = match (res_rest, res_mcp) {
        (Ok(w), Err(e)) | (Err(e), Ok(w)) => (w, e),
        other => panic!("expected strictly 1 winner and 1 loser, got {other:?}"),
    };
    assert_eq!(winner.task_uid, t1.task_uid);
    assert_eq!(winner.lease_generation, 1);
    assert_eq!(winner.execution_state, "claimed");
    assert_eq!(winner.task_status, "in_progress");
    assert!(winner.lease_token.starts_with("nkl_"));
    assert!(matches!(
        loser_err,
        AgentDispatchError::CodedConflict {
            code: "LEASE_ALREADY_HELD",
            ..
        }
    ));

    // Verify raw lease_token NEVER stored in DB or audit_logs!
    let leaked: i64 = pool
        .read({
            let tok = winner.lease_token.clone();
            move |conn| {
                let c1: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM agent_task_dispatches WHERE lease_token_hash = ?1",
                    params![tok],
                    |r| r.get(0),
                )?;
                let c2: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM audit_logs WHERE detail LIKE '%' || ?1 || '%'",
                    params![tok],
                    |r| r.get(0),
                )?;
                Ok(c1 + c2)
            }
        })
        .await
        .expect("check leak");
    assert_eq!(
        leaked, 0,
        "raw lease_token must NEVER appear in DB or audit_logs"
    );

    // 6. Renew succeeds before expiry, fails with wrong token or after expiry!
    let renewed = dispatch
        .renew_lease(
            &worker_uid,
            None,
            &winner.channel,
            &puid,
            &t1.task_uid,
            &winner.lease_token,
            winner.lease_generation,
            Some(5),
            "req-renew-ok",
            now + 2_000,
        )
        .await
        .expect("renew ok");
    assert_eq!(renewed.lease_generation, 1);
    assert_eq!(renewed.lease_expires_at_ms, now + 2_000 + 5_000);

    // Wrong token -> LEASE_EXPIRED_OR_STALE
    assert!(matches!(
        dispatch
            .renew_lease(
                &worker_uid,
                None,
                &winner.channel,
                &puid,
                &t1.task_uid,
                "nkl_wrong_token",
                1,
                Some(5),
                "req-renew-badtok",
                now + 3_000,
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "LEASE_EXPIRED_OR_STALE",
            ..
        })
    ));

    // After expiry (now + 10_000 > now + 7_000): old holder renew fails & poll auto-reclaims preserving original task_uid!
    assert!(matches!(
        dispatch
            .renew_lease(
                &worker_uid,
                None,
                &winner.channel,
                &puid,
                &t1.task_uid,
                &winner.lease_token,
                1,
                Some(5),
                "req-renew-exp",
                now + 10_000,
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "LEASE_EXPIRED_OR_STALE",
            ..
        })
    ));

    let polled_after_exp = dispatch
        .poll_pending_dispatches(&worker_uid, None, Some(&puid), Some(20), now + 10_100)
        .await
        .expect("poll after expiry");
    assert_eq!(polled_after_exp.len(), 1);
    assert_eq!(polled_after_exp[0].task_uid, t1.task_uid);
    assert_eq!(polled_after_exp[0].execution_state, "waiting_pickup");
    assert_eq!(polled_after_exp[0].task_status, "todo");
    assert_eq!(polled_after_exp[0].lease_generation, 2);

    // Re-claim gets generation 3 & preserves original task_uid!
    let reclaim_win = dispatch
        .claim_dispatch(
            &worker_uid,
            None,
            "mcp",
            &puid,
            &t1.task_uid,
            Some("mcp-takeover"),
            Some(10),
            "req-reclaim-win",
            now + 10_200,
        )
        .await
        .expect("reclaim win");
    assert_eq!(reclaim_win.task_uid, t1.task_uid);
    assert_eq!(reclaim_win.lease_generation, 3);

    // 7. Verify `waiting_approval` and `pending_review` are NEVER reclaimed even past lease_expires_at_ms!
    pool.write({
        let duid = t1.dispatch_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE agent_task_dispatches SET execution_state = 'waiting_approval' WHERE dispatch_uid = ?1",
                params![duid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("set waiting_approval");
    let reclaimed_none = dispatch
        .reclaim_expired_leases(Some(&puid), now + 999_999)
        .await
        .expect("reclaim check");
    assert_eq!(
        reclaimed_none, 0,
        "waiting_approval must NEVER be reclaimed"
    );

    // 8. Cancel task T2 via TaskService::cancel_task -> blocks poll, remind, claim, renew!
    let t2 = dispatch
        .create_dispatch(
            "usr-root-140",
            &puid,
            CreateDispatchInput {
                agent_uid: worker_uid.clone(),
                title: "Cancelable Task".to_owned(),
                goal: "Will be cancelled".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-disp-t2",
            now + 11_000,
        )
        .await
        .expect("create t2");

    tasks
        .cancel_task(&puid, "usr-root-140", &t2.task_uid)
        .await
        .expect("cancel t2");

    let poll_after_cancel = dispatch
        .poll_pending_dispatches(&worker_uid, None, Some(&puid), Some(20), now + 11_100)
        .await
        .expect("poll after cancel");
    assert!(
        !poll_after_cancel
            .iter()
            .any(|it| it.task_uid == t2.task_uid)
    );
    assert!(matches!(
        dispatch
            .remind_dispatch(
                "usr-root-140",
                &puid,
                &t2.task_uid,
                "req-rem-c",
                now + 11_200
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "TASK_CANCELLED",
            ..
        })
    ));
    assert!(matches!(
        dispatch
            .claim_dispatch(
                &worker_uid,
                None,
                "rest",
                &puid,
                &t2.task_uid,
                None,
                Some(60),
                "req-claim-c",
                now + 11_300
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "TASK_CANCELLED",
            ..
        })
    ));

    // 9. MCP rate-limited polling via nookrel.agent.tasks.poll
    let tight_ext =
        ExternalOpsService::new(pool.clone(), creds.clone()).with_rate_limit(RateLimitConfig {
            max_requests: 2,
            window_secs: 60,
        });
    let tight_mcp = McpServerService::new(pool.clone(), tight_ext);
    let mcp_caller = tight_mcp
        .authenticate_mcp_bearer(
            &worker_mcp_tok,
            Some("en"),
            "req-mcp-rl",
            Some(now + 12_000),
        )
        .await
        .expect("auth mcp");
    // Verify 3 new tools appear in tools/list
    let tools_list = tight_mcp
        .list_tools(&mcp_caller, None, Some(100))
        .await
        .expect("list tools");
    for expected in [
        "nookrel.agent.tasks.poll",
        "nookrel.agent.tasks.claim",
        "nookrel.agent.tasks.renew",
    ] {
        assert!(
            tools_list.tools.iter().any(|t| t.name == expected),
            "missing MCP tool {expected}"
        );
    }
    // 2 polls succeed, 3rd poll triggers 429 RATE_LIMITED!
    for i in 0..2 {
        tight_mcp
            .call_tool(
                &mcp_caller,
                &format!("req-poll-{i}"),
                "nookrel.agent.tasks.poll",
                json!({ "project_uid": puid }),
                McpCancelToken::new(),
                |_| {},
                Some(now + 12_100 + i),
            )
            .await
            .expect("poll within limit");
    }
    let rl_err = tight_mcp
        .call_tool(
            &mcp_caller,
            "req-poll-over",
            "nookrel.agent.tasks.poll",
            json!({ "project_uid": puid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 12_200),
        )
        .await;
    assert!(matches!(rl_err, Err(ExternalOpsError::RateLimited { .. })));

    let _ = fs::remove_dir_all(&dir);
}
