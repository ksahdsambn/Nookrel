//! T146 Adapter Integration Tests.
//!
//! Covers workspace basic settings persistence, extended offboarding preview
//! (open tasks, pending approvals, pending deliveries, owned automations, owned
//! agents), offboarding handover transferring open tasks/automations/deliveries
//! while pausing transferred independent service Agents for explicit
//! reconfirmation (PRD 11.2#3c), blocking REST/MCP/status="active" until
//! reconfirmation, restoring access after reconfirm_service_identity, and
//! copying a richly populated project with real AI context and disabled
//! automation rules with zero credential/webhook/session/audit leakage.

use nookrel_adapters::agent_management::{
    AgentManagementService, AgentProjectGrantInput, AgentWizardInput,
};
use nookrel_adapters::automations::{AutomationService, CreateAutomationRuleInput, ScheduleSpec};
use nookrel_adapters::credentials::{CredentialError, CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::offboarding::{OffboardingError, OffboardingService};
use nookrel_adapters::project_templates::{
    CopyProjectInput, ProjectCopySelection, ProjectTemplateService,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::table_fields::preview_delete_field;
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t146-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t146', 'T146 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[tokio::test]
async fn t146_offboarding_reconfirm_workspace_settings_and_secure_project_copy() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let credentials = CredentialService::new(pool.clone());
    let offboarding = OffboardingService::new(pool.clone());
    let agent_mgmt = AgentManagementService::new(pool.clone(), credentials.clone());
    let automations = AutomationService::new(pool.clone());
    let templates = ProjectTemplateService::new(pool.clone());

    let now_ms = 1_766_500_000_000i64;
    let root_id = seed_human(&pool, "usr-root-146", "root146", "root_admin", now_ms).await;
    let _alice_id = seed_human(&pool, "usr-alice-146", "alice146", "member", now_ms).await;
    let _bob_id = seed_human(&pool, "usr-bob-146", "bob146", "member", now_ms).await;

    // 1. Workspace basic settings default & update
    let ws0 = offboarding
        .get_workspace_settings()
        .await
        .expect("default workspace settings");
    assert_eq!(ws0.workspace_name, "Nookrel");
    assert_eq!(ws0.default_locale, "zh-CN");
    let ws1 = offboarding
        .update_workspace_settings(
            "usr-root-146",
            "Acme Workspace",
            "en",
            "Asia/Shanghai",
            "req-ws-146",
            now_ms,
        )
        .await
        .expect("update workspace settings");
    assert_eq!(ws1.workspace_name, "Acme Workspace");
    assert_eq!(ws1.default_locale, "en");
    assert_eq!(ws1.default_timezone, "Asia/Shanghai");

    // 2. Seed rich source project with table, AI context, private AI session, webhook,
    //    open task, pending approval, pending delivery, enabled automation, and Agent owned by alice!
    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-146",
            "req-p146",
            CreateProjectInput {
                name: "Source Prod Project".to_owned(),
                description: "Rich project for handover & copy".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    let tbl = tables
        .create_table(
            &puid,
            "Orders",
            "Order table",
            Some(vec![
                CreateFieldInput {
                    name: "OrderNo".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Status".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-root-146",
        )
        .await
        .expect("create table");
    let status_fuid = tbl.fields[1].field_uid.clone();

    // Add alice as project_admin
    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout
                 ) VALUES (?1, 'usr-alice-146', 'human', 'project_admin', 1, 1, 1)",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("add alice");

    // Create independent service Agent owned by alice with REST + MCP tokens
    let wiz = agent_mgmt
        .create_agent_wizard(
            "usr-root-146",
            AgentWizardInput {
                display_name: "AliceOpsBot".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "AO".to_owned(),
                responsibility: "Ops sync".to_owned(),
                owner_user_uid: "usr-alice-146".to_owned(),
                locale: "en".to_owned(),
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: true,
                can_create_project: false,
                ttl_days: Some(30),
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 5000,
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: puid.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec!["tasks".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
            },
            "http://127.0.0.1:8080",
            "req-wiz-146",
            now_ms,
        )
        .await
        .expect("agent wizard");
    let ag_uid = wiz.agent.agent_uid.clone();
    let rest_tok = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "rest")
        .expect("rest token")
        .raw_token_once
        .clone();
    let mcp_tok = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mcp token")
        .raw_token_once
        .clone();

    // Verify REST & MCP tokens work before handover
    credentials
        .verify_agent_token(&rest_tok, TokenChannel::Rest, now_ms)
        .await
        .expect("rest ok before handover");
    credentials
        .verify_agent_token(&mcp_tok, TokenChannel::Mcp, now_ms)
        .await
        .expect("mcp ok before handover");

    // Create an enabled automation rule owned by alice referencing Orders.Status
    let rule = automations
        .create_rule(
            "usr-root-146",
            &puid,
            CreateAutomationRuleInput {
                name: "Alice Order Rule".to_owned(),
                description: "Notify on order status update".to_owned(),
                template_key: None,
                trigger_type: "record_updated".to_owned(),
                schedule_spec: ScheduleSpec::default(),
                timezone: "UTC".to_owned(),
                filter: json!({ "table_uid": tbl.table_uid, "watched_field_uids": [status_fuid] }),
                action_type: "notify".to_owned(),
                action_config: json!({
                    "message": "Order changed",
                    "table_uid": tbl.table_uid,
                    "input_field_uids": [status_fuid]
                }),
                executor_kind: "human".to_owned(),
                executor_uid: Some("usr-alice-146".to_owned()),
                approval_threshold: "always_preview".to_owned(),
                preauth_uid: None,
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: Some("usr-alice-146".to_owned()),
                table_uid: Some(tbl.table_uid.clone()),
                referenced_field_uids: vec![status_fuid.clone()],
            },
            "req-aut-146",
            now_ms,
        )
        .await
        .expect("create rule");
    let _ = automations
        .set_rule_enabled(
            "usr-root-146",
            &rule.rule_uid,
            Some(true),
            "req-en-146",
            now_ms,
        )
        .await
        .expect("enable rule");

    // Seed open task, pending approval, active dispatch lease + pending delivery,
    // AI project context, private AI session, webhook subscription, and inbound webhook source.
    pool.write({
        let pid = proj.id;
        let puid_c = puid.clone();
        let ag_c = ag_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, list_id, title, description, status, priority,
                    assignee_uid, assignee_kind, version, created_by_uid, updated_by_uid,
                    created_at_ms, updated_at_ms
                 ) VALUES ('tsk_open_146', ?1, NULL, 'Alice Open Task', '', 'in_progress', 'high',
                           'usr-alice-146', 'human', 1, 'usr-alice-146', 'usr-alice-146', ?2, ?2)",
                params![pid, now_ms],
            )?;
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, list_id, title, description, status, priority,
                    assignee_uid, assignee_kind, version, created_by_uid, updated_by_uid,
                    created_at_ms, updated_at_ms
                 ) VALUES ('tsk_disp_146', ?1, NULL, 'Agent Dispatched Task', '', 'in_progress', 'medium',
                           ?2, 'agent', 1, 'usr-alice-146', 'usr-alice-146', ?3, ?3)",
                params![pid, ag_c, now_ms],
            )?;
            let disp_task_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO agent_task_dispatches (
                    dispatch_uid, task_id, task_uid, project_id, project_uid, agent_uid,
                    assigner_user_uid, goal, execution_state, lease_generation,
                    lease_token_hash, lease_channel, lease_holder_id,
                    lease_claimed_at_ms, lease_expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES ('dsp_146', ?1, 'tsk_disp_146', ?2, ?3, ?4, 'usr-alice-146', 'Sync',
                           'running', 1, 'hash123', 'rest', 'holder1', ?5, ?6, ?5, ?5)",
                params![disp_task_id, pid, puid_c, ag_c, now_ms, now_ms + 300_000],
            )?;
            conn.execute(
                "INSERT INTO agent_task_deliveries (
                    delivery_uid, dispatch_uid, task_uid, project_id, project_uid, agent_uid,
                    revision_no, channel, deliverable_links_json, change_summary,
                    verification_passed, verification_report_json, status,
                    effective_reviewer_uid, reviewer_takeover, created_at_ms
                 ) VALUES ('del_146', 'dsp_146', 'tsk_disp_146', ?1, ?2, ?3, 1, 'rest',
                           '[]', 'Initial delivery', 1, '{}', 'pending_review',
                           'usr-alice-146', 0, ?4)",
                params![pid, puid_c, ag_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO ai_change_plans (
                    plan_uid, project_id, project_uid, session_uid, initiator_uid, executor_uid,
                    channel, title, summary_json, status, scope_json, input_versions_json,
                    target_versions_json, impact_summary_json, conflict_details_json,
                    plan_hash, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES ('pln_146', ?1, ?2, NULL, 'usr-alice-146', 'usr-alice-146',
                           'builtin_ai', 'Pending plan', '{}', 'pending_approval', '{}', '[]',
                           '[]', '{}', '{}', 'h146', ?3, ?4, ?4)",
                params![pid, puid_c, now_ms + 86_400_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO ai_approvals (
                    approval_uid, plan_uid, project_id, project_uid, approval_kind, channel,
                    initiator_uid, initiator_kind, executor_uid, executor_kind, bound_plan_hash,
                    bound_input_versions_json, bound_target_versions_json, bound_active_item_uids_json,
                    required_permission_json, status, decision_mode, preauth_uid, decided_by_uid,
                    decided_by_kind, decision_reason, lock_verified_at_ms, verified_resource_keys_json,
                    consumed_by_run_uid, consumed_at_ms, expires_at_ms, created_at_ms, updated_at_ms,
                    decided_at_ms
                 ) VALUES ('apr_146', 'pln_146', ?1, ?2, 'write_approval', 'builtin_ai',
                           'usr-alice-146', 'human', 'usr-alice-146', 'human', 'h146',
                           '[]', '[]', '[]', '{}', 'pending', 'manual', NULL, NULL,
                           NULL, '', NULL, '[]', NULL, NULL, ?3, ?4, ?4, NULL)",
                params![pid, puid_c, now_ms + 86_400_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO project_ai_configs (
                    project_id, project_uid, background, role_prompt, glossary_json,
                    default_model_uid, reference_doc_uids_json, prompt_templates_json,
                    project_rules, allowed_content_policy_json, allowed_actions_policy_json,
                    outbound_data_policy_json, updated_by_uid, updated_at_ms, version
                 ) VALUES (?1, ?2, 'Enterprise ERP context', 'Act as PMO assistant', '[]',
                           'mdl_secret_binding', '[]', '[]', 'Always cite records', '{}', '{}',
                           '{\"allow_external_model\":false,\"strip_sensitive_fields\":true}',
                           'usr-alice-146', ?3, 1)",
                params![pid, puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO ai_sessions (
                    session_uid, owner_uid, project_uid, title,
                    status, created_at_ms, updated_at_ms
                 ) VALUES ('ais_priv_146', 'usr-alice-146', ?1, 'Private Alice Chat',
                           'active', ?2, ?2)",
                params![puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO webhook_subscriptions (
                    webhook_uid, project_uid, name, target_url, allow_approved_private,
                    subscribed_events_json, signing_secret_uid, secret_fingerprint, secret_prefix,
                    enabled, created_by_uid, created_at_ms, updated_at_ms
                 ) VALUES ('whk_146', ?1, 'Prod Hook', 'https://hooks.example.com/ev', 0,
                           '[\"task.completed\"]', 'sec_146', 'fp146', 'whsec_146', 1,
                           'usr-alice-146', ?2, ?2)",
                params![puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO inbound_webhook_sources (
                    source_uid, project_id, project_uid, name, signing_secret_uid,
                    secret_fingerprint, secret_prefix, allowed_event_types_json, enabled,
                    created_by_uid, created_at_ms, updated_at_ms
                 ) VALUES ('whin_146', ?1, ?2, 'CI Inbound', 'sec_in_146',
                           'fpin146', 'whsec_in', '[\"*\"]', 1, 'usr-alice-146', ?3, ?3)",
                params![pid, puid_c, now_ms],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed cross-module records");

    // 3. Offboarding preview MUST list all 5 dependency categories for alice!
    let preview = offboarding
        .preview_offboarding("usr-alice-146")
        .await
        .expect("preview");
    assert_eq!(preview.open_tasks.len(), 1);
    assert_eq!(preview.pending_approvals.len(), 1);
    assert_eq!(preview.pending_deliveries.len(), 1);
    assert_eq!(preview.owned_automations.len(), 1);
    assert_eq!(preview.owned_agents.len(), 1);

    // 4. Execute handover alice -> bob: tasks, automations (paused), deliveries, and agents
    //    (paused with needs_owner_reconfirmation = true + lease invalidated)!
    let ho = offboarding
        .execute_handover(
            "usr-root-146",
            "usr-alice-146",
            "usr-bob-146",
            true,
            "req-ho-146",
            now_ms + 1_000,
        )
        .await
        .expect("handover");
    assert_eq!(ho.tasks_transferred, 1);
    assert_eq!(ho.agents_transferred, 1);
    assert_eq!(ho.agents_paused_for_reconfirm, 1);
    assert_eq!(ho.automations_transferred, 1);
    assert_eq!(ho.pending_deliveries_reassigned, 1);
    assert!(ho.member_disabled);

    // Verify automation transferred to bob AND paused!
    let rules_after_ho = automations
        .list_rules("usr-root-146", Some(&puid))
        .await
        .expect("list rules");
    assert_eq!(rules_after_ho[0].executor_uid, "usr-bob-146");
    assert!(!rules_after_ho[0].enabled);

    // Verify dispatch lease invalidated & delivery reassigned to bob with reviewer_takeover = 1!
    let (lease_hash, disp_state, rev_uid, takeover): (Option<String>, String, Option<String>, i64) =
        pool.read(|conn| {
            let (lh, st): (Option<String>, String) = conn.query_row(
                "SELECT lease_token_hash, execution_state FROM agent_task_dispatches WHERE dispatch_uid = 'dsp_146'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let (ru, tk): (Option<String>, i64) = conn.query_row(
                "SELECT effective_reviewer_uid, reviewer_takeover FROM agent_task_deliveries WHERE delivery_uid = 'del_146'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok((lh, st, ru, tk))
        })
        .await
        .expect("check lease and delivery");
    assert!(lease_hash.is_none());
    assert_eq!(disp_state, "waiting_pickup");
    assert_eq!(rev_uid.as_deref(), Some("usr-bob-146"));
    assert_eq!(takeover, 1);

    // Verify transferred Agent is paused + needs_owner_reconfirmation = true!
    let ag_paused = agent_mgmt
        .get_agent_detail(&ag_uid, "http://127.0.0.1:8080", now_ms + 2_000)
        .await
        .expect("detail");
    assert_eq!(ag_paused.status, "paused");
    assert!(ag_paused.needs_owner_reconfirmation);
    assert_eq!(ag_paused.owner_user_uid, "usr-bob-146");

    // REST & MCP tokens MUST be rejected while paused/unconfirmed!
    assert_eq!(
        credentials
            .verify_agent_token(&rest_tok, TokenChannel::Rest, now_ms + 2_000)
            .await
            .expect_err("rest must be rejected"),
        CredentialError::TokenRevoked
    );
    assert_eq!(
        credentials
            .verify_agent_token(&mcp_tok, TokenChannel::Mcp, now_ms + 2_000)
            .await
            .expect_err("mcp must be rejected"),
        CredentialError::TokenRevoked
    );

    // Naive set_agent_status("active") MUST be refused with ServiceIdentityReconfirmRequired!
    let status_err = offboarding
        .set_agent_status(
            "usr-root-146",
            &ag_uid,
            "active",
            "req-bypass",
            now_ms + 2_000,
        )
        .await
        .expect_err("naive activation must fail");
    assert!(matches!(
        status_err,
        OffboardingError::ServiceIdentityReconfirmRequired
    ));

    // Explicit reconfirm_service_identity restores active status & REST/MCP access!
    let reconfirmed = agent_mgmt
        .reconfirm_service_identity(
            "usr-root-146",
            &ag_uid,
            "http://127.0.0.1:8080",
            "req-reconfirm",
            now_ms + 3_000,
        )
        .await
        .expect("reconfirm");
    assert_eq!(reconfirmed.status, "active");
    assert!(!reconfirmed.needs_owner_reconfirmation);
    assert_eq!(
        reconfirmed.reconfirmed_by_uid.as_deref(),
        Some("usr-root-146")
    );
    credentials
        .verify_agent_token(&rest_tok, TokenChannel::Rest, now_ms + 3_000)
        .await
        .expect("rest restored after reconfirm");
    credentials
        .verify_agent_token(&mcp_tok, TokenChannel::Mcp, now_ms + 3_000)
        .await
        .expect("mcp restored after reconfirm");

    // 5. Re-enable automation on source project, then copy project with
    //    include_ai_context=true & include_automations=true!
    let _ = automations
        .set_rule_enabled(
            "usr-root-146",
            &rule.rule_uid,
            Some(true),
            "req-re-en-146",
            now_ms + 4_000,
        )
        .await
        .expect("re-enable rule");

    let copied = templates
        .copy_project(
            root_id,
            "usr-root-146",
            "req-copy-146",
            &puid,
            CopyProjectInput {
                new_name: "Copied Safe Project".to_owned(),
                selection: ProjectCopySelection {
                    include_ai_context: true,
                    include_automations: true,
                    ..ProjectCopySelection::default()
                },
                include_ai_context: true,
                include_automations: true,
            },
        )
        .await
        .expect("copy project");
    assert!(copied.copied_ai_context);
    assert_eq!(copied.copied_automations_count, 1);
    let new_puid = copied.project_uid.clone();
    let new_ruid = copied
        .automation_uid_map
        .get(&rule.rule_uid)
        .expect("mapped rule uid")
        .clone();
    assert_ne!(new_ruid, rule.rule_uid);

    // Copied automation MUST be disabled (`enabled == false`), with field dep registered on copied table!
    let copied_rules = automations
        .list_rules("usr-root-146", Some(&new_puid))
        .await
        .expect("copied rules");
    assert_eq!(copied_rules.len(), 1);
    assert!(!copied_rules[0].enabled);

    let new_tuid = copied
        .table_uid_map
        .get(&tbl.table_uid)
        .expect("copied table")
        .clone();
    let copied_tbl = tables
        .get_table(&new_puid, &new_tuid)
        .await
        .expect("get copied table");
    let copied_status_fuid = copied_tbl
        .fields
        .iter()
        .find(|f| f.name == "Status")
        .expect("copied status field")
        .field_uid
        .clone();
    let dep_preview = pool
        .read({
            let tuid_c = new_tuid.clone();
            let fields = copied_tbl.fields.clone();
            let sf = copied_status_fuid.clone();
            move |conn| {
                let tid: i64 = conn.query_row(
                    "SELECT id FROM tbl_tables WHERE table_uid = ?1",
                    params![tuid_c],
                    |r| r.get(0),
                )?;
                Ok(preview_delete_field(conn, tid, &fields, &sf))
            }
        })
        .await
        .expect("db")
        .expect("preview");
    assert!(
        dep_preview
            .dependencies
            .iter()
            .any(|d| d.consumer_kind == "automation_rule" && d.consumer_uid == new_ruid)
    );

    // Verify ZERO leakage of secrets, webhooks, private AI sessions, agent tokens, or source activity!
    let (ai_bg, ai_model, wh_cnt, in_wh_cnt, sess_cnt, ag_tok_cnt, act_cnt): (
        String,
        Option<String>,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = pool
        .read({
            let np = new_puid.clone();
            move |conn| {
                let (bg, mdl): (String, Option<String>) = conn.query_row(
                    "SELECT background, default_model_uid FROM project_ai_configs WHERE project_uid = ?1",
                    params![np],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let wh: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM webhook_subscriptions WHERE project_uid = ?1",
                    params![np],
                    |r| r.get(0),
                )?;
                let in_wh: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM inbound_webhook_sources WHERE project_uid = ?1",
                    params![np],
                    |r| r.get(0),
                )?;
                let sess: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM ai_sessions WHERE project_uid = ?1",
                    params![np],
                    |r| r.get(0),
                )?;
                let tok: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM agent_tokens WHERE project_uid = ?1",
                    params![np],
                    |r| r.get(0),
                )?;
                let act: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM activity_entries WHERE project_uid = ?1",
                    params![np],
                    |r| r.get(0),
                )?;
                Ok((bg, mdl, wh, in_wh, sess, tok, act))
            }
        })
        .await
        .expect("verify zero leakage");
    assert_eq!(ai_bg, "Enterprise ERP context");
    assert!(ai_model.is_none());
    assert_eq!(wh_cnt, 0);
    assert_eq!(in_wh_cnt, 0);
    assert_eq!(sess_cnt, 0);
    assert_eq!(ag_tok_cnt, 0);
    assert_eq!(act_cnt, 0);

    let _ = fs::remove_dir_all(&dir);
}
