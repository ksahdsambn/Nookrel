//! T142 Adapter Integration Tests.
//!
//! Covers dual-channel deliverable submission, server-side readback verification,
//! pending_review state keeping tasks.status = in_progress and immune to post-TTL re-dispatch,
//! human return preserving immutable revisions and feedback without rolling back committed docs,
//! MCP re-claim and rev2 resubmission, downgraded assigner rejection with project_admin live
//! reviewer takeover in MineService, Agent self-approval rejection, authorized auto-complete
//! strictly requiring allow_auto_complete && verification_passed, independent Agent and channel
//! activity attribution, and PRD 11.2 7-group MCP parity inventory.

use nookrel_adapters::agent_dispatch::{
    AgentDispatchError, AgentDispatchService, CreateDispatchInput, DeliverableLinkInput,
    SubmitDeliveryInput,
};
use nookrel_adapters::agent_management::{
    AgentManagementService, AgentProjectGrantInput, AgentWizardInput,
};
use nookrel_adapters::credentials::CredentialService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::ExternalOpsService;
use nookrel_adapters::mcp_server::{McpCancelToken, McpServerService};
use nookrel_adapters::mine::MineService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use rusqlite::params;
use serde_json::json;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t142-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t142', 'T142 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
async fn t142_delivery_review_return_takeover_autocomplete_and_activity_attribution() {
    let dir = temp_dir("delivery");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let mgmt = AgentManagementService::new(pool.clone(), creds.clone());
    let dispatch = AgentDispatchService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext);
    let projects = ProjectService::new(pool.clone());
    let mine = MineService::new(pool.clone());

    let now = 1_765_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-142", "root142", "root_admin", now).await;
    let assigner_id = seed_human(&pool, "usr-assigner-142", "assigner142", "member", now).await;
    let padmin_id = seed_human(&pool, "usr-padmin-142", "padmin142", "member", now).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-142",
            "req-p142",
            CreateProjectInput {
                name: "T142 Delivery Project".to_owned(),
                description: "Delivery review workspace".to_owned(),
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
        .expect("create project");
    let puid = proj.project_uid.clone();

    // Add assigner (editor) and project_admin (project_admin) + seed a real committed doc1
    let doc_uid = "doc_t142_artifact_1".to_owned();
    pool.write({
        let pid = proj.id;
        let duid = doc_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-assigner-142', 'human', 'editor', 0, 0, 0, '', '')",
                params![pid],
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-padmin-142', 'human', 'project_admin', 1, 1, 1, '', '')",
                params![pid],
            )?;
            conn.execute(
                "INSERT INTO doc_documents (
                    doc_uid, project_id, title, current_version, plain_text, block_order_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, 'Q4 Cost Analysis', 1, 'Initial committed analysis', '[]',
                           'usr-assigner-142', 'usr-assigner-142', ?3, ?3)",
                params![duid, pid, now],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed members and doc");

    let wiz = mgmt
        .create_agent_wizard(
            "usr-root-142",
            AgentWizardInput {
                display_name: "DeliveryBot142".to_owned(),
                responsibility: "Drafts docs and submits deliverables".to_owned(),
                owner_user_uid: "usr-root-142".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "DB".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: puid.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec!["tasks".to_owned(), "docs".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: true,
                web_username: Some("delivery_bot_142".to_owned()),
                web_password: Some("DeliveryBot!2026".to_owned()),
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: Some(30),
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-142",
            now,
        )
        .await
        .expect("create agent");
    let agent_uid = wiz.agent.agent_uid.clone();
    let agent_mcp_tok = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mcp tok")
        .raw_token_once
        .clone();

    // -------------------------------------------------------------------------
    // 1. Old lease rejected (409) -> Valid REST submit -> pending_review + in_progress + post-TTL safe
    // -------------------------------------------------------------------------
    let t1 = dispatch
        .create_dispatch(
            "usr-assigner-142",
            &puid,
            CreateDispatchInput {
                agent_uid: agent_uid.clone(),
                title: "Prepare Q4 Cost Analysis".to_owned(),
                goal: "Write Q4 Cost Analysis doc".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: "Link Q4 Cost Analysis doc".to_owned(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: false,
            },
            "req-d-t1",
            now,
        )
        .await
        .expect("dispatch t1");

    let c1_old = dispatch
        .claim_dispatch(
            &agent_uid,
            None,
            "rest",
            &puid,
            &t1.task_uid,
            Some("rest-1"),
            Some(5),
            "req-c1-old",
            now + 10,
        )
        .await
        .expect("claim1");

    // Reclaim after lease expiry, re-claim as c1_new (gen=3)
    assert_eq!(
        dispatch
            .reclaim_expired_leases(Some(&puid), now + 10_000)
            .await
            .expect("reclaim"),
        1
    );
    let c1_new = dispatch
        .claim_dispatch(
            &agent_uid,
            None,
            "rest",
            &puid,
            &t1.task_uid,
            Some("rest-2"),
            Some(5),
            "req-c1-new",
            now + 10_010,
        )
        .await
        .expect("claim2");
    assert!(c1_new.lease_generation > c1_old.lease_generation);

    // Old lease submit MUST be rejected with LEASE_EXPIRED_OR_STALE and zero delivery saved!
    assert!(matches!(
        dispatch
            .submit_delivery(
                &agent_uid,
                None,
                "rest",
                &puid,
                &t1.task_uid,
                SubmitDeliveryInput {
                    lease_token: c1_old.lease_token.clone(),
                    lease_generation: c1_old.lease_generation,
                    deliverable_links: vec![DeliverableLinkInput {
                        resource_type: "doc".to_owned(),
                        resource_uid: doc_uid.clone(),
                        label: "Q4 Cost Analysis".to_owned(),
                        version: Some(1),
                    }],
                    change_summary: "Stale attempt".to_owned(),
                    self_check_passed: Some(true),
                },
                "req-stale-submit",
                now + 10_020,
            )
            .await,
        Err(AgentDispatchError::CodedConflict {
            code: "LEASE_EXPIRED_OR_STALE",
            ..
        })
    ));
    assert!(
        dispatch
            .list_deliveries_for_actor("usr-assigner-142", &puid, &t1.task_uid)
            .await
            .expect("list empty")
            .is_empty()
    );

    // Valid REST submit with synthetic secret in summary -> redacted, verified, pending_review, in_progress!
    let sub1 = dispatch
        .submit_delivery(
            &agent_uid,
            None,
            "rest",
            &puid,
            &t1.task_uid,
            SubmitDeliveryInput {
                lease_token: c1_new.lease_token.clone(),
                lease_generation: c1_new.lease_generation,
                deliverable_links: vec![DeliverableLinkInput {
                    resource_type: "doc".to_owned(),
                    resource_uid: doc_uid.clone(),
                    label: "Q4 Cost Analysis".to_owned(),
                    version: Some(1),
                }],
                change_summary: "Completed draft rev1 with nka_rest_SECRET_DELIVERY_999".to_owned(),
                self_check_passed: Some(true),
            },
            "req-sub1",
            now + 10_030,
        )
        .await
        .expect("submit rev1");
    assert_eq!(sub1.delivery.revision_no, 1);
    assert_eq!(sub1.delivery.channel, "rest");
    assert!(sub1.delivery.verification_passed);
    assert_eq!(sub1.delivery.status, "pending_review");
    assert!(!sub1.delivery.change_summary.contains("SECRET_DELIVERY_999"));
    assert!(sub1.delivery.change_summary.contains("[REDACTED]"));
    assert_eq!(sub1.dispatch.execution_state, "pending_review");
    assert_eq!(sub1.dispatch.task_status, "in_progress");
    assert!(sub1.dispatch.lease_expires_at_ms.is_none());
    assert_eq!(sub1.dispatch.deliveries_count, 1);

    // Advance far past 5s lease TTL -> reclaim & poll MUST NOT touch or return pending_review task!
    assert_eq!(
        dispatch
            .reclaim_expired_leases(Some(&puid), now + 600_000)
            .await
            .expect("reclaim post ttl"),
        0
    );
    let polled_pending = dispatch
        .poll_pending_dispatches(&agent_uid, None, Some(&puid), Some(20), now + 600_100)
        .await
        .expect("poll pending");
    assert!(!polled_pending.iter().any(|d| d.task_uid == t1.task_uid));

    // -------------------------------------------------------------------------
    // 2. Human Return preserves rev1 + feedback + committed doc -> MCP re-claim & rev2
    // -------------------------------------------------------------------------
    // Empty feedback rejected
    assert!(matches!(
        dispatch
            .decide_delivery(
                "usr-assigner-142",
                &puid,
                &t1.task_uid,
                &sub1.delivery.delivery_uid,
                false,
                "   ",
                "req-ret-empty",
                now + 600_200,
            )
            .await,
        Err(AgentDispatchError::InvalidInput(_))
    ));

    let ret1 = dispatch
        .decide_delivery(
            "usr-assigner-142",
            &puid,
            &t1.task_uid,
            &sub1.delivery.delivery_uid,
            false,
            "Please add cost breakdown",
            "req-ret1",
            now + 600_300,
        )
        .await
        .expect("return rev1");
    assert_eq!(ret1.delivery.status, "returned");
    assert_eq!(ret1.delivery.review_feedback, "Please add cost breakdown");
    assert_eq!(ret1.dispatch.execution_state, "waiting_pickup");
    assert_eq!(ret1.dispatch.task_status, "in_progress");

    // Verify committed doc1 is 100% untouched (return NEVER rolls back committed docs!)
    let doc_text: String = pool
        .read({
            let duid = doc_uid.clone();
            move |conn| {
                conn.query_row(
                    "SELECT plain_text FROM doc_documents WHERE doc_uid = ?1 AND deleted_at_ms IS NULL",
                    params![duid],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("doc still intact");
    assert_eq!(doc_text, "Initial committed analysis");

    // Agent re-claims via MCP & submits rev2 via MCP!
    let mcp_caller = mcp
        .authenticate_mcp_bearer(
            &agent_mcp_tok,
            Some("en"),
            "req-mcp-auth",
            Some(now + 600_400),
        )
        .await
        .expect("mcp auth");
    let mcp_claim = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-c2",
            "nookrel.agent.tasks.claim",
            json!({ "project_uid": puid, "task_uid": t1.task_uid, "lease_ttl_secs": 30 }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 600_500),
        )
        .await
        .expect("mcp claim");
    let m_tok = mcp_claim.structured_content["data"]["lease_token"]
        .as_str()
        .expect("m tok")
        .to_owned();
    let m_gen = mcp_claim.structured_content["data"]["lease_generation"]
        .as_i64()
        .expect("m gen");

    let mcp_del2 = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-del2",
            "nookrel.agent.tasks.deliver",
            json!({
                "project_uid": puid,
                "task_uid": t1.task_uid,
                "lease_token": m_tok,
                "lease_generation": m_gen,
                "deliverable_links": [{
                    "resource_type": "doc",
                    "resource_uid": doc_uid,
                    "label": "Q4 Cost Analysis v2",
                    "version": 1
                }],
                "change_summary": "Added full cost breakdown in rev2",
                "self_check_passed": true
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 600_600),
        )
        .await
        .expect("mcp deliver rev2");
    let del2_uid = mcp_del2.structured_content["data"]["delivery"]["delivery_uid"]
        .as_str()
        .expect("del2 uid")
        .to_owned();
    assert_eq!(
        mcp_del2.structured_content["data"]["delivery"]["revision_no"],
        2
    );
    assert_eq!(
        mcp_del2.structured_content["data"]["delivery"]["channel"],
        "mcp"
    );
    assert_eq!(
        mcp_del2.structured_content["data"]["delivery"]["status"],
        "pending_review"
    );

    // Verify nookrel.agent.tasks.deliveries.list preserves BOTH rev1 (returned + feedback) and rev2 (pending_review)
    let mcp_list = mcp
        .call_tool(
            &mcp_caller,
            "req-mcp-list",
            "nookrel.agent.tasks.deliveries.list",
            json!({ "project_uid": puid, "task_uid": t1.task_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 600_700),
        )
        .await
        .expect("mcp list deliveries");
    let items = mcp_list.structured_content["data"]["items"]
        .as_array()
        .expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["revision_no"], 1);
    assert_eq!(items[0]["status"], "returned");
    assert_eq!(items[0]["review_feedback"], "Please add cost breakdown");
    assert_eq!(items[1]["revision_no"], 2);
    assert_eq!(items[1]["status"], "pending_review");

    // -------------------------------------------------------------------------
    // 3. Agent self-approval blocked + Downgraded assigner rejected + project_admin Mine takeover
    // -------------------------------------------------------------------------
    let agent_web_uid: String = pool
        .read({
            let auid = agent_uid.clone();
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
        .expect("agent web uid");
    assert!(matches!(
        dispatch
            .decide_delivery(
                &agent_web_uid,
                &puid,
                &t1.task_uid,
                &del2_uid,
                true,
                "self approve",
                "req-self-app",
                now + 600_800,
            )
            .await,
        Err(AgentDispatchError::CodedForbidden {
            code: "AGENT_SELF_APPROVAL_FORBIDDEN",
            ..
        })
    ));

    // Downgrade usr-assigner-142 to viewer!
    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "UPDATE project_memberships SET role = 'viewer'
                 WHERE project_id = ?1 AND subject_uid = 'usr-assigner-142'",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("downgrade assigner");

    // Downgraded assigner rejected with 403 REVIEWER_PERMISSION_REQUIRED & removed from Mine pending queue
    assert!(matches!(
        dispatch
            .decide_delivery(
                "usr-assigner-142",
                &puid,
                &t1.task_uid,
                &del2_uid,
                true,
                "trying as viewer",
                "req-viewer-app",
                now + 600_900,
            )
            .await,
        Err(AgentDispatchError::CodedForbidden {
            code: "REVIEWER_PERMISSION_REQUIRED",
            ..
        })
    ));
    let assigner_mine = mine
        .get_workspace(assigner_id, "usr-assigner-142", 7, now + 600_950)
        .await
        .expect("assigner mine");
    assert!(assigner_mine.pending_agent_deliveries.is_empty());

    // project_admin sees rev2 in Mine with reviewer_takeover == true and approves!
    let padmin_mine = mine
        .get_workspace(padmin_id, "usr-padmin-142", 7, now + 601_000)
        .await
        .expect("padmin mine");
    let mine_item = padmin_mine
        .pending_agent_deliveries
        .iter()
        .find(|d| d.delivery_uid == del2_uid)
        .expect("rev2 visible in project_admin mine");
    assert!(mine_item.reviewer_takeover);
    assert_eq!(mine_item.revision_no, 2);
    assert_eq!(mine_item.channel, "mcp");
    assert!(mine_item.verification_passed);

    let approved = dispatch
        .decide_delivery(
            "usr-padmin-142",
            &puid,
            &t1.task_uid,
            &del2_uid,
            true,
            "Takeover approved",
            "req-padmin-app",
            now + 601_100,
        )
        .await
        .expect("padmin approve");
    assert_eq!(approved.delivery.status, "approved");
    assert!(approved.delivery.reviewer_takeover);
    assert_eq!(approved.dispatch.execution_state, "completed");
    assert_eq!(approved.dispatch.task_status, "done");
    assert_eq!(approved.dispatch.progress_percent, 100);

    // Disappears from Mine after approval
    let padmin_mine_after = mine
        .get_workspace(padmin_id, "usr-padmin-142", 7, now + 601_200)
        .await
        .expect("padmin mine after");
    assert!(
        !padmin_mine_after
            .pending_agent_deliveries
            .iter()
            .any(|d| d.delivery_uid == del2_uid)
    );

    // Verify independent Agent identity + channel attribution in activity_entries!
    let channels: Vec<(String, String, String)> = pool
        .read({
            let tuid = t1.task_uid.clone();
            move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT actor_kind, actor_uid, channel FROM activity_entries
                     WHERE resource_uid = ?1 AND action = 'agent.delivery_submitted'
                     ORDER BY id ASC",
                )?;
                let rows = stmt
                    .query_map(params![tuid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            }
        })
        .await
        .expect("activity rows");
    assert_eq!(channels.len(), 2);
    assert_eq!(
        channels[0],
        ("agent".to_owned(), agent_uid.clone(), "rest".to_owned())
    );
    assert_eq!(
        channels[1],
        ("agent".to_owned(), agent_uid.clone(), "mcp".to_owned())
    );

    // -------------------------------------------------------------------------
    // 4. Auto-Complete Gating: Broken/Empty Links DO NOT Auto-Complete; Verified Link DOES!
    // -------------------------------------------------------------------------
    let t2 = dispatch
        .create_dispatch(
            "usr-padmin-142",
            &puid,
            CreateDispatchInput {
                agent_uid: agent_uid.clone(),
                title: "Auto-complete unverified test".to_owned(),
                goal: "Broken link must NOT auto-complete".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: true,
            },
            "req-d-t2",
            now + 700_000,
        )
        .await
        .expect("t2");
    let c2 = dispatch
        .claim_dispatch(
            &agent_uid,
            None,
            "rest",
            &puid,
            &t2.task_uid,
            None,
            Some(30),
            "req-c2",
            now + 700_010,
        )
        .await
        .expect("c2");
    let sub_broken = dispatch
        .submit_delivery(
            &agent_uid,
            None,
            "rest",
            &puid,
            &t2.task_uid,
            SubmitDeliveryInput {
                lease_token: c2.lease_token,
                lease_generation: c2.lease_generation,
                deliverable_links: vec![DeliverableLinkInput {
                    resource_type: "doc".to_owned(),
                    resource_uid: "doc_nonexistent_999".to_owned(),
                    label: "Ghost Doc".to_owned(),
                    version: None,
                }],
                change_summary: "Claiming done with nonexistent doc".to_owned(),
                self_check_passed: Some(true),
            },
            "req-sub-broken",
            now + 700_020,
        )
        .await
        .expect("sub broken");
    assert!(!sub_broken.delivery.verification_passed);
    assert_eq!(sub_broken.delivery.status, "pending_review");
    assert_eq!(sub_broken.dispatch.execution_state, "pending_review");
    assert_eq!(sub_broken.dispatch.task_status, "in_progress");

    let t3 = dispatch
        .create_dispatch(
            "usr-padmin-142",
            &puid,
            CreateDispatchInput {
                agent_uid: agent_uid.clone(),
                title: "Auto-complete verified test".to_owned(),
                goal: "Valid link auto-completes".to_owned(),
                due_at_ms: None,
                allowed_resources: vec![],
                required_categories: vec!["tasks".to_owned()],
                delivery_requirements: String::new(),
                dedupe_key: None,
                existing_task_uid: None,
                confirm_duplicate: false,
                allow_auto_complete: true,
            },
            "req-d-t3",
            now + 710_000,
        )
        .await
        .expect("t3");
    let c3 = dispatch
        .claim_dispatch(
            &agent_uid,
            None,
            "mcp",
            &puid,
            &t3.task_uid,
            None,
            Some(30),
            "req-c3",
            now + 710_010,
        )
        .await
        .expect("c3");
    let sub_auto = dispatch
        .submit_delivery(
            &agent_uid,
            None,
            "mcp",
            &puid,
            &t3.task_uid,
            SubmitDeliveryInput {
                lease_token: c3.lease_token,
                lease_generation: c3.lease_generation,
                deliverable_links: vec![DeliverableLinkInput {
                    resource_type: "doc".to_owned(),
                    resource_uid: doc_uid.clone(),
                    label: "Verified Q4 Doc".to_owned(),
                    version: Some(1),
                }],
                change_summary: "Low-risk verified deliverable".to_owned(),
                self_check_passed: Some(true),
            },
            "req-sub-auto",
            now + 710_020,
        )
        .await
        .expect("sub auto");
    assert!(sub_auto.delivery.verification_passed);
    assert_eq!(sub_auto.delivery.status, "auto_completed");
    assert_eq!(sub_auto.dispatch.execution_state, "completed");
    assert_eq!(sub_auto.dispatch.task_status, "done");
    assert_eq!(
        sub_auto.delivery.verification_report["verification_passed"],
        true
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t142_prd_11_2_seven_group_mcp_parity_inventory() {
    let dir = temp_dir("parity");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 16).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let mgmt = AgentManagementService::new(pool.clone(), creds.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext);
    let projects = ProjectService::new(pool.clone());

    let now = 1_765_100_000_000i64;
    let root_id = seed_human(&pool, "usr-root-p112", "rootp112", "root_admin", now).await;
    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-p112",
            "req-p112",
            CreateProjectInput {
                name: "PRD 11.2 Parity".to_owned(),
                description: String::new(),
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
        .expect("project");

    let wiz = mgmt
        .create_agent_wizard(
            "usr-root-p112",
            AgentWizardInput {
                display_name: "ParityBot".to_owned(),
                responsibility: "Full 7-group parity audit".to_owned(),
                owner_user_uid: "usr-root-p112".to_owned(),
                avatar_color: "#0f766e".to_owned(),
                avatar_initials: "PB".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: proj.project_uid.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec![
                        "tasks".to_owned(),
                        "docs".to_owned(),
                        "tables".to_owned(),
                        "table_schema".to_owned(),
                        "table_records".to_owned(),
                        "workbooks".to_owned(),
                        "files".to_owned(),
                        "file_upload".to_owned(),
                        "file_download".to_owned(),
                        "member_manage".to_owned(),
                        "execution".to_owned(),
                    ],
                    allow_export: true,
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
                can_create_project: true,
            },
            "https://nookrel.test",
            "req-wiz-p112",
            now,
        )
        .await
        .expect("agent");
    let mcp_tok = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mcp tok")
        .raw_token_once
        .clone();
    let caller = mcp
        .authenticate_mcp_bearer(&mcp_tok, Some("en"), "req-auth-p112", Some(now + 10))
        .await
        .expect("auth");
    let mut names: HashSet<String> = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = mcp
            .list_tools_at(&caller, cursor.as_deref(), Some(100), Some(now + 20))
            .await
            .expect("list tools");
        for t in page.tools {
            names.insert(t.name);
        }
        match page.next_cursor {
            Some(c) if !c.is_empty() => cursor = Some(c),
            _ => break,
        }
    }

    // PRD 11.2 7-group mandatory tool parity check
    let required_7_groups = [
        // 1. Projects & Search
        "nookrel.projects.list",
        "nookrel.projects.get",
        "nookrel.projects.request_create",
        "nookrel.projects.progress",
        "nookrel.projects.activity",
        "nookrel.search.query",
        // 2. Tasks, Comments & Agent Dispatch/Delivery Lifecycle
        "nookrel.tasks.list",
        "nookrel.tasks.create",
        "nookrel.tasks.update",
        "nookrel.tasks.complete",
        "nookrel.tasks.comments.list",
        "nookrel.tasks.comments.create",
        "nookrel.agent.tasks.poll",
        "nookrel.agent.tasks.claim",
        "nookrel.agent.tasks.renew",
        "nookrel.agent.tasks.progress",
        "nookrel.agent.tasks.block",
        "nookrel.agent.tasks.pause_approval",
        "nookrel.agent.tasks.deliver",
        "nookrel.agent.tasks.deliveries.list",
        // 3. Docs
        "nookrel.docs.list",
        "nookrel.docs.get",
        "nookrel.docs.read_blocks",
        "nookrel.docs.create",
        "nookrel.docs.local_edit",
        "nookrel.docs.diff_preview",
        "nookrel.docs.versions",
        // 4. Tables
        "nookrel.tables.list",
        "nookrel.tables.create",
        "nookrel.tables.schema.get",
        "nookrel.tables.records.query",
        "nookrel.tables.records.batch",
        "nookrel.tables.export",
        // 5. Workbooks
        "nookrel.workbooks.list",
        "nookrel.workbooks.create",
        "nookrel.workbooks.ranges.read",
        "nookrel.workbooks.ranges.write",
        "nookrel.workbooks.recalc",
        "nookrel.workbooks.verify",
        "nookrel.workbooks.export",
        // 6. Files
        "nookrel.files.list",
        "nookrel.files.upload.create",
        "nookrel.files.upload.chunk",
        "nookrel.files.upload.complete",
        "nookrel.files.download",
        "nookrel.files.parse_status",
        // 7. Execution, Approvals & Recovery
        "nookrel.plans.create",
        "nookrel.plans.submit",
        "nookrel.approvals.get",
        "nookrel.runs.get",
        "nookrel.runs.cancel",
        "nookrel.runs.retry",
        "nookrel.runs.request_restore",
        "nookrel.resources.versions",
        "nookrel.result_refs.get",
    ];
    for tool in required_7_groups {
        assert!(names.contains(tool), "missing PRD 11.2 MCP tool: {tool}");
    }

    let _ = fs::remove_dir_all(&dir);
}
