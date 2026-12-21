//! T130 Adapter Tests: External Agent Projects, Search, Progress, Activity,
//! and Independent Team-Level Agent Project Creation with Human Owner Confirmation
//! (`R03/3.2#12e`, `R03/3.2#12f`, `R11/11.2#5a`).

use nookrel_adapters::activity::{ActivityService, RecordActivityInput};
use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    ApproveProjectRequestInput, CreateProjectRequestInput, ExtActivityQuery, ExtProgressQuery,
    ExtSearchQuery, ExternalOpsError, ExternalOpsService, RejectProjectRequestInput,
    RequestedAgentScopeInput,
};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use nookrel_contracts::Locale;
use rusqlite::params;
use serde_json::{Map, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t130-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_761_000_000_000)
}

async fn seed_human(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    can_create: bool,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let tr = team_role.to_owned();
    let cc = i64::from(can_create);
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t130', 'T130 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
            params![id, tr, cc, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[tokio::test]
async fn t130_projects_search_progress_activity_and_agent_creation_cases() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());

    let now = 1_761_000_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-130", "owner130", "root_admin", true).await;

    let proj_auth = projects
        .create_blank_project(
            owner_id,
            "usr-owner-130",
            "req-p-auth",
            CreateProjectInput {
                name: "Apollo Launch".to_owned(),
                description: "Authorized project for agent".to_owned(),
                icon: "rocket".to_owned(),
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
        .expect("proj_auth");

    let proj_secret = projects
        .create_blank_project(
            owner_id,
            "usr-owner-130",
            "req-p-secret",
            CreateProjectInput {
                name: "Secret Nebula".to_owned(),
                description: "Apollo classified canary".to_owned(),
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
        .expect("proj_secret");

    // Seed tasks + sensitive table column in proj_auth + canary task in proj_secret
    let pa_id = proj_auth.id;
    let ps_id = proj_secret.id;
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO tasks (
                task_uid, project_id, title, description, status, priority,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
             ) VALUES
             ('tsk-ap-1', ?1, 'Apollo API design', 'Public spec', 'done', 'high', 'usr-owner-130', 'usr-owner-130', ?3, ?3, 1),
             ('tsk-ap-2', ?1, 'Apollo QA checklist', 'Verify launch', 'todo', 'medium', 'usr-owner-130', 'usr-owner-130', ?3, ?3, 1),
             ('tsk-sec-1', ?2, 'Apollo Secret Vault', 'Classified canary', 'todo', 'urgent', 'usr-owner-130', 'usr-owner-130', ?3, ?3, 1)",
            params![pa_id, ps_id, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed tasks");

    let tbl = tables
        .create_table(
            &proj_auth.project_uid,
            "Apollo Roster",
            "Staff list",
            Some(vec![
                CreateFieldInput {
                    name: "Name".to_owned(),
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
                    name: "Compensation Secret".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({
                        "sensitive_policy": {
                            "enabled": true,
                            "allow_view_roles": ["project_admin", "root_admin"],
                            "allow_edit_roles": ["project_admin", "root_admin"],
                            "allow_model": false,
                            "allow_agent": false
                        }
                    })),
                },
            ]),
            "usr-owner-130",
        )
        .await
        .expect("create table");
    let mut rec_vals = Map::new();
    rec_vals.insert(tbl.fields[0].field_uid.clone(), json!("Apollo Engineer"));
    rec_vals.insert(
        tbl.fields[1].field_uid.clone(),
        json!("TOPSECRET_SALARY_99999"),
    );
    let _ = tables
        .create_record(
            &proj_auth.project_uid,
            &tbl.table_uid,
            rec_vals,
            None,
            "usr-owner-130",
        )
        .await
        .expect("create record");

    for idx in 1..=3 {
        let _ = activity
            .record(RecordActivityInput {
                project_uid: proj_auth.project_uid.clone(),
                actor_uid: "usr-owner-130".to_owned(),
                actor_kind: "human".to_owned(),
                channel: "web".to_owned(),
                action: "task.updated".to_owned(),
                resource_type: "task".to_owned(),
                resource_uid: format!("tsk-ap-{idx}"),
                resource_version: idx,
                summary: format!("Activity entry #{idx}"),
                batch_uid: None,
                batch_success_count: 0,
                batch_failed_count: 0,
                batch_items: Vec::new(),
            })
            .await
            .expect("record activity");
    }

    // Create Agent with editor access on proj_auth ONLY, and initially can_create_project = false!
    let agent = agents
        .create_agent(owner_id, "PlannerBot", "External REST agent", now)
        .await
        .expect("create agent");
    agents
        .set_api_channels(agent.id, true, false, now)
        .await
        .expect("enable rest");
    let auid = agent.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout, granted_actions
             ) VALUES (?1, ?2, 'agent', 'editor', 0, 0, 0, 'tasks,docs')",
            params![pa_id, &auid],
        )?;
        Ok(())
    })
    .await
    .expect("grant agent");

    let tok = creds
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue rest token");
    let caller = ext
        .verify_rest_caller(&tok.raw_token_once, Some("en"), "req-auth", Some(now))
        .await
        .expect("verify caller");

    // 1. Project detail: authorized works, unauthorized returns uniform 404 (zero leak)
    let p_detail = ext
        .get_project(&caller, &proj_auth.project_uid)
        .await
        .expect("get authorized project");
    assert_eq!(p_detail.name, "Apollo Launch");
    assert_eq!(p_detail.total_top_tasks, 2);
    assert_eq!(p_detail.done_top_tasks, 1);

    let err_unauth = ext
        .get_project(&caller, &proj_secret.project_uid)
        .await
        .expect_err("unauthorized must 404");
    assert!(matches!(err_unauth, ExternalOpsError::NotFound(_)));

    // 2. Search: authorized hits returned, secret project & sensitive column NEVER leaked!
    let s_apollo = ext
        .search_authorized(
            &caller,
            ExtSearchQuery {
                q: "Apollo".to_owned(),
                project_uid: None,
                types: Vec::new(),
                cursor: None,
                limit: Some(50),
            },
        )
        .await
        .expect("search Apollo");
    assert!(
        s_apollo
            .items
            .iter()
            .all(|h| h.project_uid == proj_auth.project_uid)
    );
    assert!(!s_apollo.items.is_empty());

    let s_secret_col = ext
        .search_authorized(
            &caller,
            ExtSearchQuery {
                q: "TOPSECRET_SALARY_99999".to_owned(),
                project_uid: None,
                types: Vec::new(),
                cursor: None,
                limit: Some(50),
            },
        )
        .await
        .expect("search sensitive col");
    assert!(
        s_secret_col.items.is_empty(),
        "sensitive table column must NEVER match or leak to Agent search"
    );

    let s_unauth_proj = ext
        .search_authorized(
            &caller,
            ExtSearchQuery {
                q: "Secret".to_owned(),
                project_uid: Some(proj_secret.project_uid.clone()),
                types: Vec::new(),
                cursor: None,
                limit: Some(10),
            },
        )
        .await
        .expect_err("unauthorized project_uid filter must 404");
    assert!(matches!(s_unauth_proj, ExternalOpsError::NotFound(_)));

    // 3. Progress & Activity cursor pagination (404 on unauthorized, zero audit_logs leak)
    let prog = ext
        .get_project_progress(&caller, &proj_auth.project_uid, ExtProgressQuery::default())
        .await
        .expect("progress");
    assert_eq!(prog.total_top_tasks, 2);
    assert_eq!(prog.done_top_tasks, 1);
    assert!(matches!(
        ext.get_project_progress(
            &caller,
            &proj_secret.project_uid,
            ExtProgressQuery::default()
        )
        .await,
        Err(ExternalOpsError::NotFound(_))
    ));

    let act_p1 = ext
        .list_project_activity(
            &caller,
            &proj_auth.project_uid,
            ExtActivityQuery {
                action: None,
                cursor: None,
                limit: Some(2),
            },
        )
        .await
        .expect("act p1");
    assert_eq!(act_p1.items.len(), 2);
    assert!(act_p1.has_more);
    let act_p2 = ext
        .list_project_activity(
            &caller,
            &proj_auth.project_uid,
            ExtActivityQuery {
                action: None,
                cursor: act_p1.next_cursor.clone(),
                limit: Some(2),
            },
        )
        .await
        .expect("act p2");
    assert_eq!(act_p2.items.len(), 1);
    assert!(!act_p2.has_more);
    assert!(matches!(
        ext.list_project_activity(
            &caller,
            &proj_secret.project_uid,
            ExtActivityQuery::default()
        )
        .await,
        Err(ExternalOpsError::NotFound(_))
    ));

    // 4. Case A (no `can_create_project`): even though Agent has editor write on proj_auth,
    //    `request_project_creation` MUST fail `403 PROJECT_CREATE_FORBIDDEN` + denied audit!
    let err_no_cap = ext
        .request_project_creation(
            &caller,
            "req-create-denied",
            CreateProjectRequestInput {
                name: "Blocked Project".to_owned(),
                description: String::new(),
                icon: None,
                color: None,
                timezone: None,
                owner_user_uid: "usr-owner-130".to_owned(),
                requested_agent_scope: None,
                idempotency_key: Some("idem-blocked".to_owned()),
            },
            Some(now + 100),
        )
        .await
        .expect_err("must deny without can_create_project");
    let (st_cap, pl_cap) = err_no_cap.to_api_payload(Locale::En, "req-create-denied");
    assert_eq!(st_cap, 403);
    assert_eq!(pl_cap.code, "PROJECT_CREATE_FORBIDDEN");

    let denied_cnt: i64 = pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'ext.project_create_denied' AND outcome = 'denied'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .expect("audit count");
    assert_eq!(denied_cnt, 1);

    // 5. Grant independent team-level `can_create_project = true` to Agent
    ext.update_agent_ext_settings(&agent.agent_uid, Some(true), Some("en"))
        .await
        .expect("grant can_create_project");
    let caller_cap = ext
        .verify_rest_caller(
            &tok.raw_token_once,
            Some("en"),
            "req-auth-2",
            Some(now + 200),
        )
        .await
        .expect("caller with cap");
    assert!(caller_cap.can_create_project);

    // Case B: Create-right-only -> pending request (ZERO project created!) -> Agent self-approve
    // blocked 403 -> human owner approves with `grant_agent_access = false` -> Agent gets ZERO access!
    let req_b = ext
        .request_project_creation(
            &caller_cap,
            "req-create-b",
            CreateProjectRequestInput {
                name: "Human Only Project".to_owned(),
                description: "Created by agent request, no agent access".to_owned(),
                icon: None,
                color: None,
                timezone: Some("UTC".to_owned()),
                owner_user_uid: "usr-owner-130".to_owned(),
                requested_agent_scope: Some(RequestedAgentScopeInput {
                    role: Some("editor".to_owned()),
                    actions: vec!["tasks".to_owned()],
                }),
                idempotency_key: Some("idem-case-b".to_owned()),
            },
            Some(now + 300),
        )
        .await
        .expect("request case B");
    assert_eq!(req_b.status, "pending_human_confirmation");
    assert!(req_b.created_project_uid.is_none());

    // Idempotent replay returns exact same request_uid
    let req_b_replay = ext
        .request_project_creation(
            &caller_cap,
            "req-create-b-replay",
            CreateProjectRequestInput {
                name: "Human Only Project".to_owned(),
                description: "Created by agent request, no agent access".to_owned(),
                icon: None,
                color: None,
                timezone: Some("UTC".to_owned()),
                owner_user_uid: "usr-owner-130".to_owned(),
                requested_agent_scope: None,
                idempotency_key: Some("idem-case-b".to_owned()),
            },
            Some(now + 350),
        )
        .await
        .expect("replay case B");
    assert_eq!(req_b_replay.request_uid, req_b.request_uid);

    // Agent self-approval MUST fail 403 Forbidden!
    let self_apr = ext
        .approve_project_creation_request(
            &agent.agent_uid,
            false,
            "req-self-apr",
            &req_b.request_uid,
            ApproveProjectRequestInput {
                grant_agent_access: true,
                agent_role: Some("editor".to_owned()),
                granted_actions: vec!["tasks".to_owned()],
                note: None,
            },
            Some(now + 400),
        )
        .await
        .expect_err("agent self-approve must fail");
    assert!(matches!(self_apr, ExternalOpsError::Forbidden(_)));

    // Human owner approves with `grant_agent_access = false`
    let approved_b = ext
        .approve_project_creation_request(
            "usr-owner-130",
            true,
            "req-apr-b",
            &req_b.request_uid,
            ApproveProjectRequestInput {
                grant_agent_access: false,
                agent_role: None,
                granted_actions: Vec::new(),
                note: Some("Approved project without agent membership".to_owned()),
            },
            Some(now + 500),
        )
        .await
        .expect("approve case B");
    assert_eq!(approved_b.status, "approved");
    assert!(!approved_b.granted_agent_access);
    let puid_b = approved_b
        .created_project_uid
        .clone()
        .expect("created project B uid");
    assert!(puid_b.starts_with("prj-"));

    // Verify Agent has ZERO access to project B (`404 NotFound`)!
    let caller_after_b = ext
        .verify_rest_caller(
            &tok.raw_token_once,
            Some("en"),
            "req-auth-b",
            Some(now + 550),
        )
        .await
        .expect("caller after B");
    assert!(matches!(
        ext.get_project(&caller_after_b, &puid_b).await,
        Err(ExternalOpsError::NotFound(_))
    ));

    // Case C: Human approves with explicit `grant_agent_access = true` & `granted_actions = ["tasks", "docs"]`
    let req_c = ext
        .request_project_creation(
            &caller_after_b,
            "req-create-c",
            CreateProjectRequestInput {
                name: "Scoped Agent Project".to_owned(),
                description: "Agent explicitly granted tasks+docs".to_owned(),
                icon: None,
                color: None,
                timezone: Some("UTC".to_owned()),
                owner_user_uid: "usr-owner-130".to_owned(),
                requested_agent_scope: Some(RequestedAgentScopeInput {
                    role: Some("editor".to_owned()),
                    actions: vec!["tasks".to_owned(), "docs".to_owned()],
                }),
                idempotency_key: Some("idem-case-c".to_owned()),
            },
            Some(now + 600),
        )
        .await
        .expect("request case C");

    let approved_c = ext
        .approve_project_creation_request(
            "usr-owner-130",
            true,
            "req-apr-c",
            &req_c.request_uid,
            ApproveProjectRequestInput {
                grant_agent_access: true,
                agent_role: Some("editor".to_owned()),
                granted_actions: vec!["tasks".to_owned(), "docs".to_owned()],
                note: Some("Approved with explicit tasks+docs scope".to_owned()),
            },
            Some(now + 700),
        )
        .await
        .expect("approve case C");
    assert_eq!(approved_c.status, "approved");
    assert!(approved_c.granted_agent_access);
    let puid_c = approved_c
        .created_project_uid
        .clone()
        .expect("created project C uid");

    let caller_after_c = ext
        .verify_rest_caller(
            &tok.raw_token_once,
            Some("en"),
            "req-auth-c",
            Some(now + 750),
        )
        .await
        .expect("caller after C");
    let detail_c = ext
        .get_project(&caller_after_c, &puid_c)
        .await
        .expect("agent can access project C");
    assert_eq!(detail_c.my_role, "editor");
    assert_eq!(
        detail_c.granted_actions,
        vec!["tasks".to_owned(), "docs".to_owned()]
    );
    assert!(!detail_c.allow_export);

    // Reject flow: zero project created
    let req_rej = ext
        .request_project_creation(
            &caller_after_c,
            "req-create-rej",
            CreateProjectRequestInput {
                name: "Rejected Project".to_owned(),
                description: String::new(),
                icon: None,
                color: None,
                timezone: None,
                owner_user_uid: "usr-owner-130".to_owned(),
                requested_agent_scope: None,
                idempotency_key: Some("idem-rej".to_owned()),
            },
            Some(now + 800),
        )
        .await
        .expect("request reject");
    let rejected = ext
        .reject_project_creation_request(
            "usr-owner-130",
            true,
            "req-do-rej",
            &req_rej.request_uid,
            RejectProjectRequestInput {
                note: Some("Not needed".to_owned()),
            },
            Some(now + 900),
        )
        .await
        .expect("reject");
    assert_eq!(rejected.status, "rejected");
    assert!(rejected.created_project_uid.is_none());

    let _ = fs::remove_dir_all(&dir);
}
