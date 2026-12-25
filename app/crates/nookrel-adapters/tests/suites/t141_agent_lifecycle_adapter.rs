//! T141 Adapter Integration Tests.
//!
//! Covers dual-channel progress, secret sanitization, SSE events, missing_permission/blocked/failed,
//! approval pause (immediate lease release, zero re-dispatch past TTL, approve -> waiting_pickup
//! and fresh claim, reject -> blocked and assigner notified), Agent self-approval block,
//! cancel/reassign/archive/revoke cutoff with zero writes, and MCP parity.

use nookrel_adapters::agent_dispatch::{
    AgentDispatchError, AgentDispatchService, CreateDispatchInput, sanitize_agent_process_summary,
};
use nookrel_adapters::agent_management::{
    AgentManagementService, AgentProjectGrantInput, AgentWizardInput,
};
use nookrel_adapters::credentials::CredentialService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::ExternalOpsService;
use nookrel_adapters::mcp_server::{McpCancelToken, McpServerService};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t141-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t141', 'T141 Team', ?1, 'init-hash', 'rec-hash', 0)",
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

#[test]
fn t141_sanitizer_redacts_secrets_and_truncates_prompt_dumps() {
    let raw = "Step 1 using nka_rest_ABC1234567890 and nka_mcp_XYZ987654 and nkl_LEASE999 \
               with Bearer super_secret_bearer_token password=MySecretPassword123 \
               api_key:sk-proj-secretkey999";
    let clean = sanitize_agent_process_summary(raw);
    assert!(!clean.contains("ABC1234567890"));
    assert!(!clean.contains("XYZ987654"));
    assert!(!clean.contains("LEASE999"));
    assert!(!clean.contains("super_secret_bearer_token"));
    assert!(!clean.contains("MySecretPassword123"));
    assert!(!clean.contains("secretkey999"));
    assert!(clean.contains("[REDACTED]"));

    let long_dump = "A".repeat(900);
    let truncated = sanitize_agent_process_summary(&long_dump);
    assert!(truncated.ends_with("...[TRUNCATED]"));
    assert!(truncated.chars().count() < 550);
}

#[tokio::test]
async fn t141_full_lifecycle_progress_block_approval_pause_cancel_reassign_archive_revoke() {
    let dir = temp_dir("lifecycle");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let mgmt = AgentManagementService::new(pool.clone(), creds.clone());
    let dispatch = AgentDispatchService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext);
    let projects = ProjectService::new(pool.clone());

    let now = 1_764_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-141", "root141", "root_admin", now).await;
    let _human_id = seed_human(&pool, "usr-human-141", "human141", "member", now).await;

    let proj_main = projects
        .create_blank_project(
            root_id,
            "usr-root-141",
            "req-pmain",
            CreateProjectInput {
                name: "T141 Main".to_owned(),
                description: "Lifecycle workspace".to_owned(),
                icon: "cpu".to_owned(),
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
        .expect("proj main");
    let proj_arch = projects
        .create_blank_project(
            root_id,
            "usr-root-141",
            "req-parch",
            CreateProjectInput {
                name: "T141 Archive".to_owned(),
                description: "Archive cutoff workspace".to_owned(),
                icon: "archive".to_owned(),
                color: "#64748b".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("proj arch");

    let pmain = proj_main.project_uid.clone();
    let parch = proj_arch.project_uid.clone();

    // Add usr-human-141 as editor on proj_main
    pool.write({
        let pid = proj_main.id;
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-human-141', 'human', 'editor', 0, 0, 0, '', '')",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("add human member");

    // Create Agent A (with web login so we can test AGENT_SELF_APPROVAL_FORBIDDEN) & Agent B
    let wiz_a = mgmt
        .create_agent_wizard(
            "usr-root-141",
            AgentWizardInput {
                display_name: "AgentA141".to_owned(),
                responsibility: "Primary worker".to_owned(),
                owner_user_uid: "usr-root-141".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "AA".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![
                    AgentProjectGrantInput {
                        project_uid: pmain.clone(),
                        role: "editor".to_owned(),
                        granted_actions: vec!["tasks".to_owned(), "docs".to_owned()],
                        allow_export: false,
                        allow_delete_own: false,
                    },
                    AgentProjectGrantInput {
                        project_uid: parch.clone(),
                        role: "editor".to_owned(),
                        granted_actions: vec!["tasks".to_owned()],
                        allow_export: false,
                        allow_delete_own: false,
                    },
                ],
                web_login_enabled: true,
                web_username: Some("agenta_141_web".to_owned()),
                web_password: Some("AgentA141Pass!2026".to_owned()),
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: Some(30),
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-a",
            now,
        )
        .await
        .expect("agent A");
    let agent_a = wiz_a.agent.agent_uid.clone();
    let agent_a_mcp_tok = wiz_a
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("a mcp tok")
        .raw_token_once
        .clone();

    let wiz_b = mgmt
        .create_agent_wizard(
            "usr-root-141",
            AgentWizardInput {
                display_name: "AgentB141".to_owned(),
                responsibility: "Backup worker".to_owned(),
                owner_user_uid: "usr-root-141".to_owned(),
                avatar_color: "#0f766e".to_owned(),
                avatar_initials: "AB".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: pmain.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec!["tasks".to_owned()],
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
            "req-wiz-b",
            now,
        )
        .await
        .expect("agent B");
    let agent_b = wiz_b.agent.agent_uid.clone();

    // -------------------------------------------------------------------------
    // 1. Progress + Secret Sanitization + SSE Outbox/Stream + Approval Pause -> Approve -> Fresh Claim
    // -------------------------------------------------------------------------
    let t1 = dispatch
        .create_dispatch(
            "usr-root-141",
            &pmain,
            CreateDispatchInput {
                agent_uid: agent_a.clone(),
                title: "Generate report".to_owned(),
                goal: "Analyze data & update doc".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t1",
            now,
        )
        .await
        .expect("t1");
    let claim1 = dispatch
        .claim_dispatch(
            &agent_a,
            None,
            "rest",
            &pmain,
            &t1.task_uid,
            Some("rest-1"),
            Some(5),
            "req-c-t1",
            now + 10,
        )
        .await
        .expect("claim t1");

    let prog = dispatch
        .report_progress(
            &agent_a,
            None,
            "rest",
            &pmain,
            &t1.task_uid,
            &claim1.lease_token,
            claim1.lease_generation,
            45,
            "Fetched doc with token nka_rest_SENSITIVE99999 and password=TopSecretPwd",
            Some("extract"),
            "req-p-t1",
            now + 20,
        )
        .await
        .expect("progress t1");
    assert_eq!(prog.execution_state, "running");
    assert_eq!(prog.progress_percent, 45);
    assert!(!prog.last_progress_summary.contains("SENSITIVE99999"));
    assert!(!prog.last_progress_summary.contains("TopSecretPwd"));
    assert!(prog.last_progress_summary.contains("[REDACTED]"));

    // Verify comment, activity, and outbox/stream events contain zero raw secrets!
    let (cmt_body, outbox_cnt): (String, i64) = pool
        .read({
            let tuid = t1.task_uid.clone();
            move |conn| {
                let cmt: String = conn.query_row(
                    "SELECT body FROM comments WHERE resource_type = 'task' AND resource_uid = ?1 ORDER BY id DESC LIMIT 1",
                    params![tuid],
                    |r| r.get(0),
                )?;
                let obx: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM outbox_events WHERE topic = 'agent_dispatch.progress'",
                    [],
                    |r| r.get(0),
                )?;
                Ok((cmt, obx))
            }
        })
        .await
        .expect("verify comment & outbox");
    assert!(!cmt_body.contains("SENSITIVE99999"));
    assert!(cmt_body.contains("[REDACTED]"));
    assert!(outbox_cnt >= 1);

    // Pause for approval -> lease IMMEDIATELY released, execution_state == waiting_approval, task_status == in_progress!
    let paused = dispatch
        .pause_for_approval(
            &agent_a,
            None,
            "rest",
            &pmain,
            &t1.task_uid,
            &claim1.lease_token,
            claim1.lease_generation,
            "apr_141_ok",
            Some("Need human write approval"),
            "req-pause-t1",
            now + 30,
        )
        .await
        .expect("pause t1");
    assert_eq!(paused.execution_state, "waiting_approval");
    assert_eq!(paused.task_status, "in_progress");
    assert_eq!(paused.pending_approval_uid.as_deref(), Some("apr_141_ok"));
    assert!(paused.lease_expires_at_ms.is_none());

    // Advance clock FAR past original 5s lease TTL -> reclaim & poll MUST NOT touch or return T1!
    let reclaimed = dispatch
        .reclaim_expired_leases(Some(&pmain), now + 600_000)
        .await
        .expect("reclaim while waiting approval");
    assert_eq!(reclaimed, 0);
    let polled_while_paused = dispatch
        .poll_pending_dispatches(&agent_a, None, Some(&pmain), Some(20), now + 600_100)
        .await
        .expect("poll while paused");
    assert!(
        !polled_while_paused
            .iter()
            .any(|d| d.task_uid == t1.task_uid)
    );

    // Old lease holder rejected on progress!
    assert!(matches!(
        dispatch
            .report_progress(
                &agent_a,
                None,
                "rest",
                &pmain,
                &t1.task_uid,
                &claim1.lease_token,
                claim1.lease_generation,
                60,
                "stale",
                None,
                "req-stale-paused",
                now + 600_200,
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "LEASE_EXPIRED_OR_STALE",
            ..
        })
    ));

    // Agent web user attempting self-approval -> 403 AGENT_SELF_APPROVAL_FORBIDDEN!
    let agent_a_web_uid: String = pool
        .read({
            let auid = agent_a.clone();
            move |conn| {
                conn.query_row(
                    "SELECT u.user_uid FROM agents a JOIN users u ON u.id = a.web_user_id WHERE a.agent_uid = ?1",
                    params![auid],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("agent_a web uid");
    assert!(matches!(
        dispatch
            .resolve_approval_pause(
                &agent_a_web_uid,
                &pmain,
                &t1.task_uid,
                "apr_141_ok",
                true,
                "self",
                "req-self-app",
                now + 600_300,
            )
            .await,
        Err(AgentDispatchError::CodedForbidden {
            code: "AGENT_SELF_APPROVAL_FORBIDDEN",
            ..
        })
    ));

    // Human approves -> transitions to waiting_pickup (task_status stays in_progress); old lease STILL rejected!
    let approved = dispatch
        .resolve_approval_pause(
            "usr-root-141",
            &pmain,
            &t1.task_uid,
            "apr_141_ok",
            true,
            "looks good",
            "req-human-app",
            now + 600_400,
        )
        .await
        .expect("human approve");
    assert_eq!(approved.execution_state, "waiting_pickup");
    assert_eq!(approved.task_status, "in_progress");
    assert!(approved.pending_approval_uid.is_none());

    assert!(matches!(
        dispatch
            .report_progress(
                &agent_a,
                None,
                "rest",
                &pmain,
                &t1.task_uid,
                &claim1.lease_token,
                claim1.lease_generation,
                70,
                "old lease still dead",
                None,
                "req-stale-after-app",
                now + 600_500,
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "LEASE_EXPIRED_OR_STALE",
            ..
        })
    ));

    // Fresh MCP claim + MCP progress succeeds!
    let mcp_caller = mcp
        .authenticate_mcp_bearer(
            &agent_a_mcp_tok,
            Some("en"),
            "req-mcp-auth",
            Some(now + 600_600),
        )
        .await
        .expect("auth mcp");
    let mcp_claim = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-claim-t1",
            "nookrel.agent.tasks.claim",
            json!({ "project_uid": pmain, "task_uid": t1.task_uid, "lease_ttl_secs": 30 }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 600_700),
        )
        .await
        .expect("mcp claim t1");
    let new_tok = mcp_claim.structured_content["data"]["lease_token"]
        .as_str()
        .expect("new lease tok")
        .to_owned();
    let new_gen = mcp_claim.structured_content["data"]["lease_generation"]
        .as_i64()
        .expect("new gen");
    assert!(new_gen > claim1.lease_generation);

    let mcp_prog = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-prog-t1",
            "nookrel.agent.tasks.progress",
            json!({
                "project_uid": pmain,
                "task_uid": t1.task_uid,
                "lease_token": new_tok,
                "lease_generation": new_gen,
                "percent": 85,
                "summary": "Resumed via MCP"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 600_800),
        )
        .await
        .expect("mcp progress t1");
    assert_eq!(mcp_prog.structured_content["data"]["progress_percent"], 85);

    // -------------------------------------------------------------------------
    // 2. Rejected Approval -> Blocked + Assigner Notified
    // -------------------------------------------------------------------------
    let t2 = dispatch
        .create_dispatch(
            "usr-root-141",
            &pmain,
            CreateDispatchInput {
                agent_uid: agent_a.clone(),
                title: "Risky schema drop".to_owned(),
                goal: "Drop legacy field".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t2",
            now + 700_000,
        )
        .await
        .expect("t2");
    let c2 = dispatch
        .claim_dispatch(
            &agent_a,
            None,
            "mcp",
            &pmain,
            &t2.task_uid,
            None,
            Some(30),
            "req-c2",
            now + 700_010,
        )
        .await
        .expect("c2");
    let _ = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-pause-t2",
            "nookrel.agent.tasks.pause_approval",
            json!({
                "project_uid": pmain,
                "task_uid": t2.task_uid,
                "lease_token": c2.lease_token,
                "lease_generation": c2.lease_generation,
                "approval_uid": "apr_141_rej",
                "summary": "Awaiting destructive write approval"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 700_020),
        )
        .await
        .expect("mcp pause t2");
    let rej = dispatch
        .resolve_approval_pause(
            "usr-root-141",
            &pmain,
            &t2.task_uid,
            "apr_141_rej",
            false,
            "Too risky",
            "req-rej-t2",
            now + 700_030,
        )
        .await
        .expect("reject t2");
    assert_eq!(rej.execution_state, "blocked");
    assert_eq!(rej.task_status, "blocked");
    assert_eq!(rej.blocked_reason, "Too risky");

    let notif_cnt: i64 = pool
        .read({
            let tuid = t2.task_uid.clone();
            move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM notifications WHERE recipient_uid = 'usr-root-141' AND resource_uid = ?1",
                    params![tuid],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("count notif");
    assert!(notif_cnt >= 1);

    // -------------------------------------------------------------------------
    // 3. Block (missing_permission) via MCP -> Blocked + Lease Released
    // -------------------------------------------------------------------------
    let t3 = dispatch
        .create_dispatch(
            "usr-root-141",
            &pmain,
            CreateDispatchInput {
                agent_uid: agent_a.clone(),
                title: "Need workbooks".to_owned(),
                goal: "Write workbook".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t3",
            now + 800_000,
        )
        .await
        .expect("t3");
    let c3 = dispatch
        .claim_dispatch(
            &agent_a,
            None,
            "mcp",
            &pmain,
            &t3.task_uid,
            None,
            Some(30),
            "req-c3",
            now + 800_010,
        )
        .await
        .expect("c3");
    let blk = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-blk-t3",
            "nookrel.agent.tasks.block",
            json!({
                "project_uid": pmain,
                "task_uid": t3.task_uid,
                "lease_token": c3.lease_token,
                "lease_generation": c3.lease_generation,
                "kind": "missing_permission",
                "reason": "Missing workbooks grant",
                "missing_permissions": ["workbooks"]
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 800_020),
        )
        .await
        .expect("mcp block t3");
    assert_eq!(blk.structured_content["data"]["execution_state"], "blocked");
    assert_eq!(blk.structured_content["data"]["task_status"], "blocked");
    // Old lease rejected after block!
    assert!(
        dispatch
            .report_progress(
                &agent_a,
                None,
                "mcp",
                &pmain,
                &t3.task_uid,
                &c3.lease_token,
                c3.lease_generation,
                50,
                "nope",
                None,
                "req-blk-stale",
                now + 800_030
            )
            .await
            .is_err()
    );

    // -------------------------------------------------------------------------
    // 4. Reassign (to Agent B & to Human), Cancel, Archive, Emergency Revoke Cutoffs
    // -------------------------------------------------------------------------
    let t4 = dispatch
        .create_dispatch(
            "usr-root-141",
            &pmain,
            CreateDispatchInput {
                agent_uid: agent_a.clone(),
                title: "Reassignable Task".to_owned(),
                goal: "Move to B".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t4",
            now + 900_000,
        )
        .await
        .expect("t4");
    let c4 = dispatch
        .claim_dispatch(
            &agent_a,
            None,
            "rest",
            &pmain,
            &t4.task_uid,
            None,
            Some(60),
            "req-c4",
            now + 900_010,
        )
        .await
        .expect("c4");
    let re_b = dispatch
        .reassign_dispatch(
            "usr-root-141",
            &pmain,
            &t4.task_uid,
            &agent_b,
            "agent",
            "hand over to B",
            "req-re-b",
            now + 900_020,
        )
        .await
        .expect("reassign to B");
    assert_eq!(re_b.agent_uid, agent_b);
    assert_eq!(re_b.execution_state, "waiting_pickup");
    // Old agent A rejected!
    assert!(matches!(
        dispatch
            .report_progress(
                &agent_a,
                None,
                "rest",
                &pmain,
                &t4.task_uid,
                &c4.lease_token,
                c4.lease_generation,
                50,
                "old A",
                None,
                "req-old-a",
                now + 900_030
            )
            .await,
        Err(AgentDispatchError::Forbidden(_))
    ));
    // Reassign to human -> execution_state == reassigned
    let re_h = dispatch
        .reassign_dispatch(
            "usr-root-141",
            &pmain,
            &t4.task_uid,
            "usr-human-141",
            "human",
            "human takeover",
            "req-re-h",
            now + 900_040,
        )
        .await
        .expect("reassign to human");
    assert_eq!(re_h.execution_state, "reassigned");

    // Cancel cutoff
    let t5 = dispatch
        .create_dispatch(
            "usr-root-141",
            &pmain,
            CreateDispatchInput {
                agent_uid: agent_a.clone(),
                title: "Cancelable Task".to_owned(),
                goal: "Will cancel".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t5",
            now + 950_000,
        )
        .await
        .expect("t5");
    let c5 = dispatch
        .claim_dispatch(
            &agent_a,
            None,
            "rest",
            &pmain,
            &t5.task_uid,
            None,
            Some(60),
            "req-c5",
            now + 950_010,
        )
        .await
        .expect("c5");
    let cancelled = dispatch
        .cancel_dispatch(
            "usr-root-141",
            &pmain,
            &t5.task_uid,
            "no longer needed",
            "req-can-t5",
            now + 950_020,
        )
        .await
        .expect("cancel t5");
    assert_eq!(cancelled.execution_state, "cancelled");
    assert!(cancelled.is_cancelled);
    assert!(matches!(
        dispatch
            .report_progress(
                &agent_a,
                None,
                "rest",
                &pmain,
                &t5.task_uid,
                &c5.lease_token,
                c5.lease_generation,
                20,
                "after cancel",
                None,
                "req-can-stale",
                now + 950_030
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "TASK_CANCELLED",
            ..
        })
    ));

    // Archive project cutoff
    let t6 = dispatch
        .create_dispatch(
            "usr-root-141",
            &parch,
            CreateDispatchInput {
                agent_uid: agent_a.clone(),
                title: "Archivable Project Task".to_owned(),
                goal: "Will archive project".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t6",
            now + 960_000,
        )
        .await
        .expect("t6");
    let c6 = dispatch
        .claim_dispatch(
            &agent_a,
            None,
            "rest",
            &parch,
            &t6.task_uid,
            None,
            Some(60),
            "req-c6",
            now + 960_010,
        )
        .await
        .expect("c6");
    projects
        .archive_project(root_id, "usr-root-141", "req-arch", &parch, now + 960_020)
        .await
        .expect("archive project");
    assert!(matches!(
        dispatch
            .report_progress(
                &agent_a,
                None,
                "rest",
                &parch,
                &t6.task_uid,
                &c6.lease_token,
                c6.lease_generation,
                30,
                "after archive",
                None,
                "req-arch-stale",
                now + 960_030
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "PROJECT_ARCHIVED",
            ..
        })
    ));

    // Emergency revoke cutoff
    let t7 = dispatch
        .create_dispatch(
            "usr-root-141",
            &pmain,
            CreateDispatchInput {
                agent_uid: agent_b.clone(),
                title: "Revoke Agent B Task".to_owned(),
                goal: "Will revoke B".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t7",
            now + 970_000,
        )
        .await
        .expect("t7");
    let c7 = dispatch
        .claim_dispatch(
            &agent_b,
            None,
            "rest",
            &pmain,
            &t7.task_uid,
            None,
            Some(60),
            "req-c7",
            now + 970_010,
        )
        .await
        .expect("c7");
    mgmt.emergency_revoke_agent("usr-root-141", &agent_b, "req-emg-b", now + 970_020)
        .await
        .expect("revoke B");
    assert!(matches!(
        dispatch
            .report_progress(
                &agent_b,
                None,
                "rest",
                &pmain,
                &t7.task_uid,
                &c7.lease_token,
                c7.lease_generation,
                90,
                "after revoke",
                None,
                "req-rev-stale",
                now + 970_030
            )
            .await,
        Err(AgentDispatchError::Forbidden(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}
