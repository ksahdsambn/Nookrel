//! T137 Adapter Tests: 20 Remote MCP Collaboration Tools 1:1 REST Parity
//! (`nookrel.projects.*`, `nookrel.search.query`, `nookrel.tasks.*`,
//! `nookrel.tasks.comments.*`, `nookrel.docs.*`):
//! - Dynamic discovery hiding by category & `can_create_project` + bilingual `zh-CN`/`en`
//! - Same-permission dual-channel REST (`ExternalChannel::Rest`) vs MCP (`ExternalChannel::Mcp`)
//!   parity across all 20 operations: return scope, persisted state/versions, block-level doc
//!   preservation, zero-write `diff_preview`, stale-version `VERSION_CONFLICT`, unapproved
//!   `APPROVAL_REQUIRED` zero-write, Agent-task `AGENT_TASK_REQUIRES_DELIVERY_FLOW`,
//!   unauthorized-project `404`, `activity_entries` (`rest` vs `mcp`), and `audit_logs`
//! - Live OAuth 2.1 `user_delegated` permission ceiling on T137 collaboration tools

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    CreateProjectRequestInput, ExtActivityQuery, ExtCompleteTaskInput, ExtCreateCommentInput,
    ExtCreateDocInput, ExtCreateTaskInput, ExtDocBlockEditOp, ExtDocBlockInput,
    ExtDocLocalEditInput, ExtListTasksQuery, ExtProgressQuery, ExtSearchQuery, ExtUpdateTaskInput,
    ExternalOpsError, ExternalOpsService,
};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::mcp_server::{McpCancelToken, McpServerService};
use nookrel_adapters::oauth_service::{
    OAuthAuthorizeDecisionInput, OAuthCodeExchangeInput, OAuthRegisterClientInput, OAuthService,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_domain::sha256_b64url;
use rusqlite::params;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t137-parity-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_human(pool: &Arc<DbPool>, user_uid: &str, username: &str, team_role: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let now = "1761700000000".to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t137', 'T137 Team', ?1, 'init-hash', 'rec-hash', 0)",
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

async fn seed_preauth(
    pool: &Arc<DbPool>,
    preauth_uid: &str,
    project_id: i64,
    project_uid: &str,
    agent_uid: &str,
    owner_uid: &str,
    now: i64,
) {
    let pre_uid = preauth_uid.to_owned();
    let proj_uid = project_uid.to_owned();
    let auid = agent_uid.to_owned();
    let ouid = owner_uid.to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json, max_per_run, max_cumulative,
                window_secs, status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, 'agent',
                '[\"rest\",\"mcp\"]', '[\"tasks\",\"docs\"]', 100, 1000,
                3600, 'active', ?5, ?6, ?7, ?7
             )",
            params![
                pre_uid,
                project_id,
                proj_uid,
                auid,
                ouid,
                now + 86_400_000,
                now
            ],
        )?;
        Ok(())
    })
    .await
    .expect("seed preauth");
}

#[tokio::test]
async fn t137_mcp_rest_parity_all_20_collab_tools_and_oauth_ceiling() {
    let dir = temp_dir("collab");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext.clone());
    let oauth = OAuthService::new(pool.clone());

    let now = 1_761_700_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-137", "owner137", "root_admin").await;
    let _member_id = seed_human(&pool, "usr-member-137", "member137", "member").await;

    let proj_a = projects
        .create_blank_project(
            owner_id,
            "usr-owner-137",
            "req-pa",
            CreateProjectInput {
                name: "T137 Parity Alpha".to_owned(),
                description: "Authorized project".to_owned(),
                icon: "layers".to_owned(),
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
    let proj_secret = projects
        .create_blank_project(
            owner_id,
            "usr-owner-137",
            "req-ps",
            CreateProjectInput {
                name: "T137 Secret Vault".to_owned(),
                description: "Unauthorized project".to_owned(),
                icon: "lock".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj_secret");

    // Full dual-channel agent (REST + MCP, can_create_project = true, grants = *)
    let bot_full = agents
        .create_agent(owner_id, "ParityBotFull", "Full REST+MCP parity bot", now)
        .await
        .expect("create bot_full");
    agents
        .set_api_channels(bot_full.id, true, true, now)
        .await
        .expect("enable rest+mcp");
    let full_id = bot_full.id;
    let full_uid = bot_full.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "UPDATE agents SET can_create_project = 1 WHERE id = ?1",
            params![full_id],
        )?;
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout,
                granted_actions, explicit_deny_actions
             ) VALUES
             (?1, ?2, 'agent', 'editor', 1, 1, 0, '*', ''),
             (?1, 'usr-member-137', 'human', 'editor', 1, 1, 0, '*', '')",
            params![proj_a.id, full_uid],
        )?;
        Ok(())
    })
    .await
    .expect("grant bot_full");

    // Tasks-only agent (can_create_project = false, no docs grant)
    let bot_tasks = agents
        .create_agent(owner_id, "ParityBotTasks", "Tasks-only bot", now)
        .await
        .expect("create bot_tasks");
    agents
        .set_api_channels(bot_tasks.id, true, true, now)
        .await
        .expect("enable rest+mcp tasks");
    let tasks_uid = bot_tasks.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout,
                granted_actions, explicit_deny_actions
             ) VALUES (?1, ?2, 'agent', 'editor', 0, 0, 0, 'tasks', '')",
            params![proj_a.id, tasks_uid],
        )?;
        Ok(())
    })
    .await
    .expect("grant bot_tasks");

    let rest_tok = creds
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("rest tok");
    let mcp_tok = creds
        .issue_agent_token(bot_full.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("mcp tok");
    let tasks_mcp_tok = creds
        .issue_agent_token(bot_tasks.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("tasks mcp tok");

    let rest_caller = ext
        .verify_rest_caller(
            &rest_tok.raw_token_once,
            Some("en"),
            "req-auth-rest",
            Some(now),
        )
        .await
        .expect("verify rest");
    let mcp_caller_en = mcp
        .authenticate_mcp_bearer(
            &mcp_tok.raw_token_once,
            Some("en"),
            "req-auth-mcp-en",
            Some(now),
        )
        .await
        .expect("verify mcp en");
    let mcp_caller_zh = mcp
        .authenticate_mcp_bearer(
            &mcp_tok.raw_token_once,
            Some("zh-CN"),
            "req-auth-mcp-zh",
            Some(now),
        )
        .await
        .expect("verify mcp zh");
    let tasks_caller = mcp
        .authenticate_mcp_bearer(
            &tasks_mcp_tok.raw_token_once,
            Some("en"),
            "req-auth-tasks",
            Some(now),
        )
        .await
        .expect("verify tasks mcp");

    // -------------------------------------------------------------------------
    // 1. Dynamic Discovery + Bilingual Invariance across all 20 T137 tools
    // -------------------------------------------------------------------------
    let expected_20 = [
        "nookrel.projects.list",
        "nookrel.projects.get",
        "nookrel.projects.request_create",
        "nookrel.projects.progress",
        "nookrel.projects.activity",
        "nookrel.search.query",
        "nookrel.tasks.list",
        "nookrel.tasks.get",
        "nookrel.tasks.create",
        "nookrel.tasks.update",
        "nookrel.tasks.complete",
        "nookrel.tasks.comments.list",
        "nookrel.tasks.comments.create",
        "nookrel.docs.list",
        "nookrel.docs.get",
        "nookrel.docs.read_blocks",
        "nookrel.docs.create",
        "nookrel.docs.local_edit",
        "nookrel.docs.diff_preview",
        "nookrel.docs.versions",
    ];
    let list_en = mcp
        .list_tools_at(&mcp_caller_en, None, None, Some(now))
        .await
        .expect("list en");
    let list_zh = mcp
        .list_tools_at(&mcp_caller_zh, None, None, Some(now))
        .await
        .expect("list zh");
    assert_eq!(list_en.tools.len(), list_zh.tools.len());
    for tool_name in expected_20 {
        let te = list_en
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .unwrap_or_else(|| panic!("missing EN tool {tool_name}"));
        let tz = list_zh
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .unwrap_or_else(|| panic!("missing ZH tool {tool_name}"));
        assert_eq!(
            te.input_schema, tz.input_schema,
            "schema drifted for {tool_name}"
        );
        assert_ne!(
            te.description, tz.description,
            "description not localized for {tool_name}"
        );
    }

    // Tasks-only agent hides docs.* and projects.request_create; direct calls denied!
    let tasks_list = mcp
        .list_tools_at(&tasks_caller, None, None, Some(now))
        .await
        .expect("tasks-only list");
    let tnames: Vec<&str> = tasks_list.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(tnames.contains(&"nookrel.tasks.list"));
    assert!(tnames.contains(&"nookrel.projects.list"));
    assert!(!tnames.contains(&"nookrel.docs.list"));
    assert!(!tnames.contains(&"nookrel.docs.create"));
    assert!(!tnames.contains(&"nookrel.projects.request_create"));

    let hidden_doc = mcp
        .call_tool(
            &tasks_caller,
            "req-hidden-doc",
            "nookrel.docs.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await;
    assert!(matches!(hidden_doc, Err(ExternalOpsError::Forbidden(_))));

    let denied_create_proj = mcp
        .call_tool(
            &tasks_caller,
            "req-denied-pcreate",
            "nookrel.projects.request_create",
            json!({ "name": "Nope", "owner_user_uid": "usr-owner-137" }),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await;
    assert!(matches!(
        denied_create_proj,
        Err(ExternalOpsError::ProjectCreateForbidden(_))
    ));

    // -------------------------------------------------------------------------
    // 2. Projects & Search (6 ops) REST vs MCP Parity
    // -------------------------------------------------------------------------
    let rest_projs = ext
        .list_authorized_projects_page(&rest_caller, None, Some(20))
        .await
        .expect("rest projects.list");
    let mcp_projs = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-plist",
            "nookrel.projects.list",
            json!({ "limit": 20 }),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await
        .expect("mcp projects.list");
    let mcp_proj_uids: Vec<&str> = mcp_projs.structured_content["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["project_uid"].as_str().unwrap())
        .collect();
    let rest_proj_uids: Vec<&str> = rest_projs
        .items
        .iter()
        .map(|p| p.project_uid.as_str())
        .collect();
    assert_eq!(mcp_proj_uids, rest_proj_uids);
    assert_eq!(mcp_proj_uids, vec![proj_a.project_uid.as_str()]);

    let rest_pget = ext
        .get_project(&rest_caller, &proj_a.project_uid)
        .await
        .expect("rest projects.get");
    let mcp_pget = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-pget",
            "nookrel.projects.get",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await
        .expect("mcp projects.get");
    assert_eq!(
        mcp_pget.structured_content["data"]["project_uid"],
        rest_pget.project_uid
    );
    assert_eq!(mcp_pget.structured_content["data"]["name"], rest_pget.name);

    // Unauthorized project -> uniform NotFound (404) on BOTH channels
    assert!(matches!(
        ext.get_project(&rest_caller, &proj_secret.project_uid)
            .await,
        Err(ExternalOpsError::NotFound(_))
    ));
    assert!(matches!(
        mcp.call_tool(
            &mcp_caller_en,
            "req-mcp-pget-sec",
            "nookrel.projects.get",
            json!({ "project_uid": proj_secret.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await,
        Err(ExternalOpsError::NotFound(_))
    ));

    // projects.request_create parity (pending_human_confirmation, rest vs mcp channel)
    let rest_req = ext
        .request_project_creation(
            &rest_caller,
            "req-rest-pcr",
            CreateProjectRequestInput {
                name: "REST Requested Proj".to_owned(),
                description: "from rest".to_owned(),
                owner_user_uid: "usr-owner-137".to_owned(),
                ..Default::default()
            },
            Some(now + 100),
        )
        .await
        .expect("rest request_create");
    let mcp_req = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-pcr",
            "nookrel.projects.request_create",
            json!({
                "name": "MCP Requested Proj",
                "description": "from mcp",
                "owner_user_uid": "usr-owner-137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 200),
        )
        .await
        .expect("mcp request_create");
    assert_eq!(rest_req.status, "pending_human_confirmation");
    assert_eq!(rest_req.channel, "rest");
    assert_eq!(
        mcp_req.structured_content["data"]["status"],
        "pending_human_confirmation"
    );
    assert_eq!(mcp_req.structured_content["data"]["channel"], "mcp");

    // -------------------------------------------------------------------------
    // 3. Tasks & Comments (7 ops) REST vs MCP Parity
    // -------------------------------------------------------------------------
    // Unapproved write -> APPROVAL_REQUIRED & zero write on BOTH channels
    assert!(matches!(
        ext.create_task(
            &rest_caller,
            "req-rest-t-noapr",
            &proj_a.project_uid,
            ExtCreateTaskInput {
                title: "Blocked REST".to_owned(),
                ..Default::default()
            },
            Some(now + 300),
        )
        .await,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));
    assert!(matches!(
        mcp.call_tool(
            &mcp_caller_en,
            "req-mcp-t-noapr",
            "nookrel.tasks.create",
            json!({ "project_uid": proj_a.project_uid, "title": "Blocked MCP" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 310),
        )
        .await,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    // Verify zero tasks persisted before preauth is granted, then grant preauth!
    let zero_tasks = ext
        .list_tasks(
            &rest_caller,
            &proj_a.project_uid,
            ExtListTasksQuery::default(),
        )
        .await
        .expect("list zero tasks");
    assert!(zero_tasks.items.is_empty());

    seed_preauth(
        &pool,
        "preauth-t137",
        proj_a.id,
        &proj_a.project_uid,
        &bot_full.agent_uid,
        "usr-owner-137",
        now,
    )
    .await;

    // Pre-authorized task creation on REST & MCP
    let rest_task = ext
        .create_task(
            &rest_caller,
            "req-rest-t1",
            &proj_a.project_uid,
            ExtCreateTaskInput {
                title: "ParityKeyword REST Task".to_owned(),
                description: "created via REST".to_owned(),
                priority: Some("high".to_owned()),
                preauth_uid: Some("preauth-t137".to_owned()),
                ..Default::default()
            },
            Some(now + 400),
        )
        .await
        .expect("rest create_task");
    let mcp_task_out = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-t1",
            "nookrel.tasks.create",
            json!({
                "project_uid": proj_a.project_uid,
                "title": "ParityKeyword MCP Task",
                "description": "created via MCP",
                "priority": "high",
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 500),
        )
        .await
        .expect("mcp create_task");
    let mcp_task_uid = mcp_task_out.structured_content["data"]["task_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // tasks.list & tasks.get parity
    let rest_tlist = ext
        .list_tasks(
            &rest_caller,
            &proj_a.project_uid,
            ExtListTasksQuery::default(),
        )
        .await
        .expect("rest tasks.list");
    let mcp_tlist = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-tlist",
            "nookrel.tasks.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 600),
        )
        .await
        .expect("mcp tasks.list");
    let rest_tuids: Vec<&str> = rest_tlist
        .items
        .iter()
        .map(|t| t.task_uid.as_str())
        .collect();
    let mcp_tuids: Vec<&str> = mcp_tlist.structured_content["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["task_uid"].as_str().unwrap())
        .collect();
    assert_eq!(mcp_tuids, rest_tuids);
    assert_eq!(mcp_tuids.len(), 2);

    let rest_tget = ext
        .get_task(&rest_caller, &proj_a.project_uid, &mcp_task_uid)
        .await
        .expect("rest tasks.get");
    let mcp_tget = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-tget",
            "nookrel.tasks.get",
            json!({ "project_uid": proj_a.project_uid, "task_uid": mcp_task_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 650),
        )
        .await
        .expect("mcp tasks.get");
    assert_eq!(
        mcp_tget.structured_content["data"]["title"],
        rest_tget.title
    );
    assert_eq!(
        mcp_tget.structured_content["data"]["version"],
        rest_tget.version
    );

    // tasks.update: stale version -> VERSION_CONFLICT on MCP; valid version succeeds
    let mcp_tupd_ok = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-tupd",
            "nookrel.tasks.update",
            json!({
                "project_uid": proj_a.project_uid,
                "task_uid": mcp_task_uid,
                "expected_version": 1,
                "title": "ParityKeyword MCP Task v2",
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 700),
        )
        .await
        .expect("mcp tasks.update v1->v2");
    assert_eq!(mcp_tupd_ok.structured_content["data"]["version"], 2);

    let stale_rest = ext
        .update_task(
            &rest_caller,
            "req-rest-stale",
            &proj_a.project_uid,
            &mcp_task_uid,
            ExtUpdateTaskInput {
                expected_version: 1,
                title: Some("Stale REST".to_owned()),
                preauth_uid: Some("preauth-t137".to_owned()),
                ..Default::default()
            },
            Some(now + 750),
        )
        .await;
    let stale_mcp = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-stale",
            "nookrel.tasks.update",
            json!({
                "project_uid": proj_a.project_uid,
                "task_uid": mcp_task_uid,
                "expected_version": 1,
                "title": "Stale MCP",
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 760),
        )
        .await;
    assert!(matches!(
        stale_rest,
        Err(ExternalOpsError::VersionConflict { current_version: 2 })
    ));
    assert!(matches!(
        stale_mcp,
        Err(ExternalOpsError::VersionConflict { current_version: 2 })
    ));

    // tasks.complete: normal task succeeds; Agent-assigned task -> AGENT_TASK_REQUIRES_DELIVERY_FLOW!
    let mcp_tcomp = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-tcomp",
            "nookrel.tasks.complete",
            json!({
                "project_uid": proj_a.project_uid,
                "task_uid": mcp_task_uid,
                "expected_version": 2,
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 800),
        )
        .await
        .expect("mcp complete normal task");
    assert_eq!(mcp_tcomp.structured_content["data"]["status"], "done");

    let agent_task = ext
        .create_task(
            &rest_caller,
            "req-agent-assigned",
            &proj_a.project_uid,
            ExtCreateTaskInput {
                title: "Agent Assigned Delivery Task".to_owned(),
                assignee_uid: Some(bot_full.agent_uid.clone()),
                preauth_uid: Some("preauth-t137".to_owned()),
                ..Default::default()
            },
            Some(now + 850),
        )
        .await
        .expect("create agent-assigned task");
    assert!(matches!(
        ext.complete_task(
            &rest_caller,
            "req-rest-acomp",
            &proj_a.project_uid,
            &agent_task.task_uid,
            ExtCompleteTaskInput {
                expected_version: 1,
                preauth_uid: Some("preauth-t137".to_owned()),
                ..Default::default()
            },
            Some(now + 860),
        )
        .await,
        Err(ExternalOpsError::AgentTaskRequiresDeliveryFlow(_))
    ));
    assert!(matches!(
        mcp.call_tool(
            &mcp_caller_en,
            "req-mcp-acomp",
            "nookrel.tasks.complete",
            json!({
                "project_uid": proj_a.project_uid,
                "task_uid": agent_task.task_uid,
                "expected_version": 1,
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 870),
        )
        .await,
        Err(ExternalOpsError::AgentTaskRequiresDeliveryFlow(_))
    ));

    // tasks.comments.create & list parity
    let _rest_cmt = ext
        .create_task_comment(
            &rest_caller,
            "req-rest-cmt",
            &proj_a.project_uid,
            &rest_task.task_uid,
            ExtCreateCommentInput {
                body: "Comment from REST".to_owned(),
                preauth_uid: Some("preauth-t137".to_owned()),
                ..Default::default()
            },
            Some(now + 900),
        )
        .await
        .expect("rest comment");
    let _mcp_cmt = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-cmt",
            "nookrel.tasks.comments.create",
            json!({
                "project_uid": proj_a.project_uid,
                "task_uid": rest_task.task_uid,
                "body": "Comment from MCP",
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 950),
        )
        .await
        .expect("mcp comment");
    let rest_cmts = ext
        .list_task_comments(
            &rest_caller,
            &proj_a.project_uid,
            &rest_task.task_uid,
            None,
            Some(20),
        )
        .await
        .expect("rest list comments");
    let mcp_cmts = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-cmts",
            "nookrel.tasks.comments.list",
            json!({ "project_uid": proj_a.project_uid, "task_uid": rest_task.task_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 960),
        )
        .await
        .expect("mcp list comments");
    assert_eq!(rest_cmts.items.len(), 2);
    assert_eq!(
        mcp_cmts.structured_content["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // -------------------------------------------------------------------------
    // 4. Docs (7 ops) REST vs MCP Parity + Block Preservation + Zero-Write Diff
    // -------------------------------------------------------------------------
    let mcp_doc_out = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dcreate",
            "nookrel.docs.create",
            json!({
                "project_uid": proj_a.project_uid,
                "title": "ParityKeyword Spec Doc",
                "blocks": [
                    { "block_uid": "blk-1", "block_type": "paragraph", "plain_text": "Intro untouched" },
                    { "block_uid": "blk-2", "block_type": "paragraph", "plain_text": "Target v1" },
                    { "block_uid": "blk-3", "block_type": "paragraph", "plain_text": "Footer untouched" }
                ],
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1000),
        )
        .await
        .expect("mcp docs.create");
    let doc_uid = mcp_doc_out.structured_content["data"]["doc_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Also create a doc via REST for docs.list parity
    let _rest_doc = ext
        .create_doc(
            &rest_caller,
            "req-rest-dcreate",
            &proj_a.project_uid,
            ExtCreateDocInput {
                title: "REST Doc".to_owned(),
                blocks: vec![ExtDocBlockInput {
                    block_uid: Some("rb-1".to_owned()),
                    block_type: Some("paragraph".to_owned()),
                    plain_text: "REST body".to_owned(),
                    ..Default::default()
                }],
                preauth_uid: Some("preauth-t137".to_owned()),
                ..Default::default()
            },
            Some(now + 1050),
        )
        .await
        .expect("rest docs.create");

    let rest_dlist = ext
        .list_docs(&rest_caller, &proj_a.project_uid, None, Some(20))
        .await
        .expect("rest docs.list");
    let mcp_dlist = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dlist",
            "nookrel.docs.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1100),
        )
        .await
        .expect("mcp docs.list");
    assert_eq!(
        mcp_dlist.structured_content["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        rest_dlist.items.len()
    );

    let rest_dget = ext
        .get_doc(&rest_caller, &proj_a.project_uid, &doc_uid)
        .await
        .expect("rest docs.get");
    let mcp_dget = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dget",
            "nookrel.docs.get",
            json!({ "project_uid": proj_a.project_uid, "doc_uid": doc_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1120),
        )
        .await
        .expect("mcp docs.get");
    assert_eq!(
        mcp_dget.structured_content["data"]["current_version"],
        rest_dget.current_version
    );

    let rest_blks = ext
        .read_doc_blocks(&rest_caller, &proj_a.project_uid, &doc_uid)
        .await
        .expect("rest read_blocks");
    let mcp_blks = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dblks",
            "nookrel.docs.read_blocks",
            json!({ "project_uid": proj_a.project_uid, "doc_uid": doc_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1130),
        )
        .await
        .expect("mcp read_blocks");
    assert_eq!(
        mcp_blks.structured_content["data"]["blocks"]
            .as_array()
            .unwrap()
            .len(),
        rest_blks.len()
    );
    let blk1_hash_before = rest_blks[0].content_hash.clone();
    let blk3_hash_before = rest_blks[2].content_hash.clone();

    // docs.diff_preview parity (strictly zero-write!)
    let preview_ops = vec![ExtDocBlockEditOp {
        op: "update".to_owned(),
        block_uid: "blk-2".to_owned(),
        plain_text: Some("Target v2 via MCP".to_owned()),
        ..Default::default()
    }];
    let rest_prev = ext
        .preview_doc_diff(
            &rest_caller,
            &proj_a.project_uid,
            &doc_uid,
            ExtDocLocalEditInput {
                expected_version: 1,
                ops: preview_ops,
                ..Default::default()
            },
        )
        .await
        .expect("rest diff_preview");
    let mcp_prev = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dprev",
            "nookrel.docs.diff_preview",
            json!({
                "project_uid": proj_a.project_uid,
                "doc_uid": doc_uid,
                "expected_version": 1,
                "ops": [{ "op": "update", "block_uid": "blk-2", "plain_text": "Target v2 via MCP" }]
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1150),
        )
        .await
        .expect("mcp diff_preview");
    assert_eq!(
        serde_json::to_value(&rest_prev).unwrap(),
        mcp_prev.structured_content["data"]
    );
    // Confirm zero-write: version is still 1!
    assert_eq!(
        ext.get_doc(&rest_caller, &proj_a.project_uid, &doc_uid)
            .await
            .unwrap()
            .current_version,
        1
    );

    // docs.local_edit: updates ONLY blk-2 while blk-1 & blk-3 stay verbatim!
    let mcp_dedit = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dedit",
            "nookrel.docs.local_edit",
            json!({
                "project_uid": proj_a.project_uid,
                "doc_uid": doc_uid,
                "expected_version": 1,
                "ops": [{ "op": "update", "block_uid": "blk-2", "plain_text": "Target v2 via MCP" }],
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1200),
        )
        .await
        .expect("mcp docs.local_edit");
    assert_eq!(mcp_dedit.structured_content["data"]["current_version"], 2);
    let after_blks = ext
        .read_doc_blocks(&rest_caller, &proj_a.project_uid, &doc_uid)
        .await
        .expect("read blocks after edit");
    assert_eq!(after_blks[0].content_hash, blk1_hash_before);
    assert_eq!(after_blks[0].updated_version, 1);
    assert_eq!(after_blks[1].plain_text, "Target v2 via MCP");
    assert_eq!(after_blks[1].updated_version, 2);
    assert_eq!(after_blks[2].content_hash, blk3_hash_before);
    assert_eq!(after_blks[2].updated_version, 1);

    // Stale version on docs.local_edit -> VERSION_CONFLICT
    assert!(matches!(
        mcp.call_tool(
            &mcp_caller_en,
            "req-mcp-dedit-stale",
            "nookrel.docs.local_edit",
            json!({
                "project_uid": proj_a.project_uid,
                "doc_uid": doc_uid,
                "expected_version": 1,
                "ops": [{ "op": "update", "block_uid": "blk-2", "plain_text": "Stale" }],
                "preauth_uid": "preauth-t137"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1210),
        )
        .await,
        Err(ExternalOpsError::VersionConflict { current_version: 2 })
    ));

    // docs.versions parity
    let rest_dvers = ext
        .list_doc_versions(&rest_caller, &proj_a.project_uid, &doc_uid)
        .await
        .expect("rest docs.versions");
    let mcp_dvers = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-dvers",
            "nookrel.docs.versions",
            json!({ "project_uid": proj_a.project_uid, "doc_uid": doc_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1250),
        )
        .await
        .expect("mcp docs.versions");
    assert_eq!(rest_dvers.len(), 2);
    assert_eq!(
        mcp_dvers.structured_content["data"]["versions"]
            .as_array()
            .unwrap()
            .len(),
        rest_dvers.len()
    );

    // -------------------------------------------------------------------------
    // 5. Progress, Activity (rest vs mcp attribution) & Search Parity
    // -------------------------------------------------------------------------
    let rest_prog = ext
        .get_project_progress(
            &rest_caller,
            &proj_a.project_uid,
            ExtProgressQuery {
                as_of_ms: Some(now + 1300),
                ..Default::default()
            },
        )
        .await
        .expect("rest progress");
    let mcp_prog = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-prog",
            "nookrel.projects.progress",
            json!({ "project_uid": proj_a.project_uid, "as_of_ms": now + 1300 }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1300),
        )
        .await
        .expect("mcp progress");
    assert_eq!(
        serde_json::to_value(&rest_prog).unwrap(),
        mcp_prog.structured_content["data"]
    );

    let rest_act = ext
        .list_project_activity(
            &rest_caller,
            &proj_a.project_uid,
            ExtActivityQuery::default(),
        )
        .await
        .expect("rest activity");
    let mcp_act = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-act",
            "nookrel.projects.activity",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1350),
        )
        .await
        .expect("mcp activity");
    let act_items = mcp_act.structured_content["data"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(act_items.len(), rest_act.items.len());
    assert!(act_items.iter().any(|a| a["channel"] == "rest"));
    assert!(act_items.iter().any(|a| a["channel"] == "mcp"));

    let rest_search = ext
        .search_authorized(
            &rest_caller,
            ExtSearchQuery {
                q: "ParityKeyword".to_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("rest search");
    let mcp_search = mcp
        .call_tool(
            &mcp_caller_en,
            "req-mcp-search",
            "nookrel.search.query",
            json!({ "q": "ParityKeyword" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1400),
        )
        .await
        .expect("mcp search");
    assert_eq!(
        serde_json::to_value(&rest_search).unwrap(),
        mcp_search.structured_content["data"]
    );
    assert!(rest_search.items.len() >= 3);

    // -------------------------------------------------------------------------
    // 6. OAuth 2.1 `user_delegated` live ceiling on T137 collaboration tools
    // -------------------------------------------------------------------------
    let origin = "https://nookrel.local";
    let aud = "https://nookrel.local/mcp";
    let redirect_uri = "http://127.0.0.1:43211/cb";
    let client = oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "T137 Delegated Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec![redirect_uri.to_owned()],
                allowed_scopes: vec!["mcp:read".to_owned(), "tasks:read".to_owned()],
                linked_agent_uid: Some(bot_full.agent_uid.clone()),
            },
            Some(now + 1500),
        )
        .await
        .expect("register oauth client");
    let verifier = "t137_pkce_verifier_0123456789abcdefghijklmnopqrstuvwxyz_999999";
    let challenge = sha256_b64url(verifier.as_bytes());
    let approved = oauth
        .decide_authorization(
            "usr-member-137",
            "req-dlg-approve",
            OAuthAuthorizeDecisionInput {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: None,
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some(aud.to_owned()),
                project_uids: Some(vec![proj_a.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            origin,
            Some(now + 1600),
        )
        .await
        .expect("approve oauth");
    let oauth_tok = oauth
        .exchange_authorization_code(
            "req-dlg-exch",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: approved.code.expect("code"),
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(aud.to_owned()),
            },
            Some(now + 1700),
        )
        .await
        .expect("exchange oauth");
    let dlg_caller = mcp
        .authenticate_mcp_token(
            &oauth_tok.access_token,
            aud,
            Some("en"),
            "req-dlg-auth",
            Some(now + 1800),
        )
        .await
        .expect("auth dlg");

    // Read-only `tasks:read` allows tasks.list, hides/denies tasks.create & docs.list!
    let dlg_tools = mcp
        .list_tools_at(&dlg_caller, None, None, Some(now + 1850))
        .await
        .expect("dlg tools");
    let dlg_names: Vec<&str> = dlg_tools.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(dlg_names.contains(&"nookrel.tasks.list"));
    assert!(!dlg_names.contains(&"nookrel.tasks.create"));
    assert!(!dlg_names.contains(&"nookrel.docs.list"));

    let dlg_tlist = mcp
        .call_tool(
            &dlg_caller,
            "req-dlg-tlist",
            "nookrel.tasks.list",
            json!({ "project_uid": proj_a.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1900),
        )
        .await
        .expect("dlg tasks.list ok");
    assert_eq!(
        dlg_tlist.structured_content["identity_mode"],
        "user_delegated"
    );
    assert_eq!(
        dlg_tlist.structured_content["delegated_user_uid"],
        "usr-member-137"
    );

    let dlg_tcreate = mcp
        .call_tool(
            &dlg_caller,
            "req-dlg-tcreate",
            "nookrel.tasks.create",
            json!({ "project_uid": proj_a.project_uid, "title": "Blocked Write" }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 1950),
        )
        .await;
    assert!(matches!(dlg_tcreate, Err(ExternalOpsError::Forbidden(_))));

    // Verify audit logs recorded both allowed and denied MCP tool calls
    let (mcp_ok_cnt, mcp_deny_cnt): (i64, i64) = pool
        .read(|conn| {
            let a: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'mcp.tool_called'",
                [],
                |r| r.get(0),
            )?;
            let b: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'mcp.tool_denied'",
                [],
                |r| r.get(0),
            )?;
            Ok((a, b))
        })
        .await
        .expect("audit counts");
    assert!(mcp_ok_cnt >= 15);
    assert!(mcp_deny_cnt >= 3);

    // Ensure serde_json::Value import is exercised
    let _: Value = mcp_tlist.structured_content;

    let _ = fs::remove_dir_all(&dir);
}
