//! T139 Adapter Integration Tests:
//! Agent Management Center, API Management Overview, Isolated Token Lifecycle,
//! Allowlisted Project Member Maintenance with Human Confirmation, TOCTOU Guards,
//! and Remote MCP `member_manage` Tool Parity.

use nookrel_adapters::agent_management::{
    AgentManagementService, AgentMgmtError, AgentProjectGrantInput, AgentWizardInput,
    DecideMemberChangeInput, IssueChannelTokenInput, RequestMemberChangeInput, RotateTokenInput,
    UpdateAgentConfigInput, UpsertMemberPolicyInput,
};
use nookrel_adapters::credentials::CredentialService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{ExternalOpsError, ExternalOpsService};
use nookrel_adapters::mcp_server::{McpCancelToken, McpServerService};
use nookrel_adapters::oauth_service::{
    OAuthAuthorizeDecisionInput, OAuthCodeExchangeInput, OAuthRegisterClientInput, OAuthService,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_domain::sha256_b64url;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::sync::Arc;

const MS_PER_DAY: i64 = 24 * 60 * 60 * 1000;

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t139-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    crate::test_support::TempDirGuard::from_existing(dir)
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
             ) VALUES (1, 'team-t139', 'T139 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
async fn t139_wizard_secret_isolation_lifecycle_and_emergency_revoke() {
    let dir = temp_dir("lifecycle");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let mgmt = AgentManagementService::new(pool.clone(), creds.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext.clone());
    let projects = ProjectService::new(pool.clone());
    let oauth = OAuthService::new(pool.clone());

    let now = 1_762_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-139", "root139", "root_admin", now).await;
    let padmin_id = seed_human(&pool, "usr-padmin-139", "padmin139", "member", now).await;
    let _other_id = seed_human(&pool, "usr-other-139", "other139", "member", now).await;

    let proj_a = projects
        .create_blank_project(
            root_id,
            "usr-root-139",
            "req-pa",
            CreateProjectInput {
                name: "Project Alpha".to_owned(),
                description: "Primary workspace".to_owned(),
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
        .expect("create proj_a");
    let proj_b = projects
        .create_blank_project(
            root_id,
            "usr-root-139",
            "req-pb",
            CreateProjectInput {
                name: "Project Beta".to_owned(),
                description: "Restricted workspace".to_owned(),
                icon: "lock".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj_b");

    // Make usr-padmin-139 project_admin on proj_a ONLY (not proj_b)
    pool.write({
        let pid_a = proj_a.id;
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-padmin-139', 'human', 'project_admin', 1, 1, 1, '', '')",
                params![pid_a],
            )?;
            Ok(())
        }
    })
    .await
    .expect("grant padmin");
    let _ = padmin_id;

    // 1. Negative wizard checks: wildcard '*', project_admin role, non-root actor, bad TTL
    let bad_wildcard = mgmt
        .create_agent_wizard(
            "usr-root-139",
            AgentWizardInput {
                display_name: "BadWildcard".to_owned(),
                responsibility: "Should fail".to_owned(),
                owner_user_uid: "usr-root-139".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "BW".to_owned(),
                locale: "zh-CN".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: proj_a.project_uid.clone(),
                    role: "viewer".to_owned(),
                    granted_actions: vec!["*".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: false,
                ttl_days: None,
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-wild",
            now,
        )
        .await;
    assert!(matches!(bad_wildcard, Err(AgentMgmtError::InvalidInput(_))));

    let bad_role = mgmt
        .create_agent_wizard(
            "usr-root-139",
            AgentWizardInput {
                display_name: "BadRole".to_owned(),
                responsibility: "Should fail".to_owned(),
                owner_user_uid: "usr-root-139".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "BR".to_owned(),
                locale: "zh-CN".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: proj_a.project_uid.clone(),
                    role: "project_admin".to_owned(),
                    granted_actions: vec!["tasks".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: false,
                ttl_days: None,
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-role",
            now,
        )
        .await;
    assert!(matches!(
        bad_role,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_ROLE_CEILING_EXCEEDED",
            ..
        })
    ));

    let bad_ttl = mgmt
        .create_agent_wizard(
            "usr-root-139",
            AgentWizardInput {
                display_name: "BadTtl".to_owned(),
                responsibility: "Bad TTL".to_owned(),
                owner_user_uid: "usr-root-139".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "BT".to_owned(),
                locale: "zh-CN".to_owned(),
                project_grants: vec![],
                web_login_enabled: false,
                web_username: None,
                web_password: None,
                rest_enabled: true,
                mcp_enabled: false,
                ttl_days: Some(366),
                approval_policy: "preview".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-ttl",
            now,
        )
        .await;
    assert!(matches!(bad_ttl, Err(AgentMgmtError::InvalidInput(_))));

    // 2. Valid multi-step wizard creation with default 90d TTL, read-only default grant,
    //    web login + REST + MCP channels
    let wiz = mgmt
        .create_agent_wizard(
            "usr-root-139",
            AgentWizardInput {
                display_name: "OpsAssistant".to_owned(),
                responsibility: "Triage tasks & docs".to_owned(),
                owner_user_uid: "usr-root-139".to_owned(),
                avatar_color: "#0f766e".to_owned(),
                avatar_initials: "OA".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: proj_a.project_uid.clone(),
                    role: "viewer".to_owned(),
                    granted_actions: vec!["tasks".to_owned(), "docs".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: true,
                web_username: Some("ops_agent_web".to_owned()),
                web_password: Some("AgentStrongPass!2026".to_owned()),
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: None, // default 90 days!
                approval_policy: "preview".to_owned(),
                quota_rpm: 45,
                quota_daily_calls: 5000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-ok",
            now,
        )
        .await
        .expect("wizard create ok");

    let agent_uid = wiz.agent.agent_uid.clone();
    assert_eq!(wiz.agent.display_name, "OpsAssistant");
    assert_eq!(wiz.agent.avatar_color, "#0f766e");
    assert_eq!(wiz.agent.avatar_initials, "OA");
    assert_eq!(wiz.agent.default_ttl_days, 90);
    assert_eq!(wiz.agent.approval_policy, "preview");
    assert_eq!(wiz.agent.quota_rpm, 45);
    assert_eq!(wiz.agent.quota_daily_calls, 5000);
    assert!(wiz.agent.web_login_enabled);
    assert_eq!(wiz.agent.web_username.as_deref(), Some("ops_agent_web"));
    assert_eq!(wiz.agent.project_grants.len(), 1);
    assert_eq!(wiz.agent.project_grants[0].role, "viewer");
    assert_eq!(wiz.issued_tokens_once.len(), 2);

    let rest_tok = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "rest")
        .expect("rest token");
    let mcp_tok = wiz
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mcp token");
    assert!(rest_tok.raw_token_once.starts_with("nka_rest_"));
    assert!(mcp_tok.raw_token_once.starts_with("nka_mcp_"));
    assert_eq!(rest_tok.ttl_days, 90);
    assert_eq!(rest_tok.expires_at_ms, now + 90 * MS_PER_DAY);
    assert!(wiz.connection_guide.rest_base_url.ends_with("/api/v1/ext"));
    assert!(wiz.connection_guide.mcp_url.ends_with("/mcp"));

    // Duplicate web_username MUST return Conflict (409), never raw Db (500)!
    let dup_web = mgmt
        .create_agent_wizard(
            "usr-root-139",
            AgentWizardInput {
                display_name: "DupBot".to_owned(),
                responsibility: "Dup web user".to_owned(),
                owner_user_uid: "usr-root-139".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "DB".to_owned(),
                locale: "zh-CN".to_owned(),
                project_grants: vec![],
                web_login_enabled: true,
                web_username: Some("OPS_AGENT_WEB".to_owned()),
                web_password: Some("AgentStrongPass!2026".to_owned()),
                rest_enabled: false,
                mcp_enabled: false,
                ttl_days: Some(7),
                approval_policy: "manual_all".to_owned(),
                quota_rpm: 10,
                quota_daily_calls: 100,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-dup",
            now,
        )
        .await;
    assert!(matches!(dup_web, Err(AgentMgmtError::Conflict(_))));

    // 3. Re-read detail & API overview MUST NEVER echo plaintext secrets!
    let detail = mgmt
        .get_agent_detail(&agent_uid, "https://nookrel.test", now)
        .await
        .expect("get detail");
    let detail_json = serde_json::to_string(&detail).expect("serialize detail");
    assert!(!detail_json.contains(&rest_tok.raw_token_once));
    assert!(!detail_json.contains(&mcp_tok.raw_token_once));

    let overview = mgmt
        .get_api_management_overview("https://nookrel.test", now)
        .await
        .expect("overview");
    let overview_json = serde_json::to_string(&overview).expect("serialize overview");
    assert!(!overview_json.contains(&rest_tok.raw_token_once));
    assert!(!overview_json.contains(&mcp_tok.raw_token_once));
    assert!(
        overview
            .tokens
            .iter()
            .any(|t| t.token_uid == rest_tok.token_uid)
    );

    // 4. Connection test: non-root_admin forbidden; root_admin succeeds!
    let test_denied = mgmt
        .test_agent_connection(
            "usr-padmin-139",
            &agent_uid,
            "https://nookrel.test",
            "req-tc-deny",
            now,
        )
        .await;
    assert!(matches!(test_denied, Err(AgentMgmtError::Forbidden(_))));

    let test_ok = mgmt
        .test_agent_connection(
            "usr-root-139",
            &agent_uid,
            "https://nookrel.test",
            "req-tc-ok",
            now,
        )
        .await
        .expect("test conn ok");
    assert!(test_ok.overall_ok);
    assert!(
        test_ok
            .checks
            .iter()
            .any(|c| c.check == "rest_channel_ready" && c.ok)
    );
    assert!(
        test_ok
            .checks
            .iter()
            .any(|c| c.check == "mcp_channel_ready" && c.ok)
    );
    assert!(
        test_ok
            .checks
            .iter()
            .any(|c| c.check == "web_channel_ready" && c.ok)
    );

    // 5. Update config (shortened 7d default TTL) + issue token with empty project_uid normalized to None
    let updated = mgmt
        .update_agent_config(
            "usr-root-139",
            &agent_uid,
            UpdateAgentConfigInput {
                display_name: None,
                responsibility: None,
                avatar_color: None,
                avatar_initials: None,
                locale: None,
                default_ttl_days: Some(7),
                approval_policy: Some("preauth_low_risk".to_owned()),
                quota_rpm: Some(120),
                quota_daily_calls: None,
                rest_enabled: None,
                mcp_enabled: None,
                can_create_project: None,
            },
            "https://nookrel.test",
            "req-cfg",
            now + 100,
        )
        .await
        .expect("update config");
    assert_eq!(updated.default_ttl_days, 7);
    assert_eq!(updated.approval_policy, "preauth_low_risk");
    assert_eq!(updated.quota_rpm, 120);

    let extra_rest = mgmt
        .issue_channel_token(
            "usr-root-139",
            &agent_uid,
            IssueChannelTokenInput {
                channel: "rest".to_owned(),
                project_uid: Some("   ".to_owned()),
                label: "short-lived".to_owned(),
                ttl_days: None, // inherits shortened 7d default
            },
            "https://nookrel.test",
            "req-iss-extra",
            now + 200,
        )
        .await
        .expect("issue extra rest");
    assert_eq!(extra_rest.ttl_days, 7);
    assert!(extra_rest.project_uid.is_none());

    // 6. project_admin boundary: CAN grant own project, CANNOT touch other project or issue tokens!
    let padmin_grant = mgmt
        .set_agent_project_grant(
            "usr-padmin-139",
            &agent_uid,
            AgentProjectGrantInput {
                project_uid: proj_a.project_uid.clone(),
                role: "editor".to_owned(),
                granted_actions: vec!["tasks".to_owned(), "docs".to_owned()],
                allow_export: false,
                allow_delete_own: false,
            },
            "https://nookrel.test",
            "req-pa-grant",
            now + 300,
        )
        .await
        .expect("padmin grants own project");
    assert_eq!(padmin_grant.project_grants[0].role, "editor");

    let padmin_other_proj = mgmt
        .set_agent_project_grant(
            "usr-padmin-139",
            &agent_uid,
            AgentProjectGrantInput {
                project_uid: proj_b.project_uid.clone(),
                role: "viewer".to_owned(),
                granted_actions: vec!["tasks".to_owned()],
                allow_export: false,
                allow_delete_own: false,
            },
            "https://nookrel.test",
            "req-pb-deny",
            now + 310,
        )
        .await;
    assert!(matches!(
        padmin_other_proj,
        Err(AgentMgmtError::Forbidden(_))
    ));

    let padmin_issue_tok = mgmt
        .issue_channel_token(
            "usr-padmin-139",
            &agent_uid,
            IssueChannelTokenInput {
                channel: "rest".to_owned(),
                project_uid: None,
                label: "unauthorized".to_owned(),
                ttl_days: Some(7),
            },
            "https://nookrel.test",
            "req-tok-deny",
            now + 320,
        )
        .await;
    assert!(matches!(
        padmin_issue_tok,
        Err(AgentMgmtError::Forbidden(_))
    ));

    // 7. Planned rotation + single-channel revoke isolation + lost-key reissue validation
    let rotated_rest = mgmt
        .rotate_token(
            "usr-root-139",
            &agent_uid,
            &rest_tok.token_uid,
            RotateTokenInput {
                ttl_days: Some(14),
                label: Some("rotated-rest".to_owned()),
                revoke_old_immediately: true,
            },
            "https://nookrel.test",
            "req-rot-1",
            now + 400,
        )
        .await
        .expect("rotate rest");
    assert_eq!(rotated_rest.ttl_days, 14);
    assert_ne!(rotated_rest.raw_token_once, rest_tok.raw_token_once);

    // Old REST token is revoked; new rotated REST token works!
    let old_verify = ext
        .verify_rest_caller(
            &rest_tok.raw_token_once,
            Some("en"),
            "req-v-old",
            Some(now + 450),
        )
        .await;
    assert!(matches!(old_verify, Err(ExternalOpsError::TokenRevoked(_))));

    let new_verify = ext
        .verify_rest_caller(
            &rotated_rest.raw_token_once,
            Some("en"),
            "req-v-new",
            Some(now + 460),
        )
        .await
        .expect("rotated rest works");
    assert_eq!(new_verify.agent_uid, agent_uid);

    // Single-channel revoke of rotated REST token MUST NOT disrupt MCP token!
    let rev_meta = mgmt
        .revoke_single_token(
            "usr-root-139",
            &agent_uid,
            &rotated_rest.token_uid,
            "single_channel_test",
            "req-rev-single",
            now + 500,
        )
        .await
        .expect("revoke single rest");
    assert_eq!(rev_meta.status, "revoked");
    assert_eq!(rev_meta.revoke_reason, "single_channel_test");

    assert!(matches!(
        ext.verify_rest_caller(
            &rotated_rest.raw_token_once,
            Some("en"),
            "req-v-rev",
            Some(now + 510)
        )
        .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));
    let mcp_still_ok = mcp
        .authenticate_mcp_bearer(
            &mcp_tok.raw_token_once,
            Some("en"),
            "req-v-mcp",
            Some(now + 520),
        )
        .await
        .expect("mcp unaffected by rest revoke");
    assert_eq!(mcp_still_ok.agent_uid, agent_uid);

    // Verify verify_channel_caller updated agents.last_used_at_ms!
    let detail_after_call = mgmt
        .get_agent_detail(&agent_uid, "https://nookrel.test", now + 530)
        .await
        .expect("detail after call");
    assert_eq!(detail_after_call.last_used_at_ms, Some(now + 520));

    // Lost-key reissue with invalid TTL MUST fail WITHOUT revoking extra_rest!
    let bad_reissue = mgmt
        .reissue_lost_token(
            "usr-root-139",
            &agent_uid,
            &extra_rest.token_uid,
            Some(0),
            "https://nookrel.test",
            "req-reissue-bad",
            now + 550,
        )
        .await;
    assert!(matches!(bad_reissue, Err(AgentMgmtError::InvalidInput(_))));
    // extra_rest must still be valid!
    ext.verify_rest_caller(
        &extra_rest.raw_token_once,
        Some("en"),
        "req-v-still-alive",
        Some(now + 560),
    )
    .await
    .expect("extra_rest not revoked by failed reissue");

    // Valid lost-key reissue revokes extra_rest & issues brand-new replacement!
    let reissued = mgmt
        .reissue_lost_token(
            "usr-root-139",
            &agent_uid,
            &extra_rest.token_uid,
            Some(30),
            "https://nookrel.test",
            "req-reissue-ok",
            now + 600,
        )
        .await
        .expect("reissue ok");
    assert!(matches!(
        ext.verify_rest_caller(
            &extra_rest.raw_token_once,
            Some("en"),
            "req-v-lost",
            Some(now + 610)
        )
        .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));
    ext.verify_rest_caller(
        &reissued.raw_token_once,
        Some("en"),
        "req-v-reissued",
        Some(now + 620),
    )
    .await
    .expect("reissued works");

    // 8. Seed an OAuth delegation + web session, then execute emergency revoke -> kills EVERYTHING!
    let reg = oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "T139 OAuth Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://127.0.0.1:9999/cb".to_owned()],
                allowed_scopes: vec!["mcp:read".to_owned()],
                linked_agent_uid: Some(agent_uid.clone()),
            },
            Some(now + 650),
        )
        .await
        .expect("register oauth client");
    let verifier = "v1234567890123456789012345678901234567890123456";
    let challenge = sha256_b64url(verifier.as_bytes());
    let auth_code = oauth
        .decide_authorization(
            "usr-root-139",
            "req-oauth-auth",
            OAuthAuthorizeDecisionInput {
                client_id: reg.client_id.clone(),
                redirect_uri: "http://127.0.0.1:9999/cb".to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read".to_owned()),
                state: Some("s1".to_owned()),
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some("https://nookrel.test/mcp".to_owned()),
                project_uids: Some(vec![proj_a.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            "https://nookrel.test",
            Some(now + 660),
        )
        .await
        .expect("oauth authorize")
        .code
        .expect("auth code");
    let oauth_tok = oauth
        .exchange_authorization_code(
            "req-oauth-tok",
            OAuthCodeExchangeInput {
                client_id: reg.client_id.clone(),
                code: auth_code,
                redirect_uri: "http://127.0.0.1:9999/cb".to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some("https://nookrel.test/mcp".to_owned()),
            },
            Some(now + 670),
        )
        .await
        .expect("oauth exchange");

    // Seed web session for agent's web_user_id
    pool.write({
        let auid = agent_uid.clone();
        move |conn| {
            let wid: i64 = conn.query_row(
                "SELECT web_user_id FROM agents WHERE agent_uid = ?1",
                params![auid],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES ('ses-agt-139', ?1, 'thash-agt-139', 'csrf-agt', 'test', '127.0.0.1', 1, ?2, ?2, ?3)",
                params![wid, now + 680, now + 3_600_000],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed agent web session");

    let emg = mgmt
        .emergency_revoke_agent("usr-root-139", &agent_uid, "req-emg", now + 700)
        .await
        .expect("emergency revoke");
    assert_eq!(emg["status"], "revoked");

    // All tokens, OAuth access token, and web session MUST be dead!
    assert!(matches!(
        ext.verify_rest_caller(
            &reissued.raw_token_once,
            Some("en"),
            "req-emg-r",
            Some(now + 710)
        )
        .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));
    assert!(matches!(
        mcp.authenticate_mcp_bearer(
            &mcp_tok.raw_token_once,
            Some("en"),
            "req-emg-m",
            Some(now + 720)
        )
        .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));
    assert!(matches!(
        oauth
            .verify_oauth_access_token(
                &oauth_tok.access_token,
                "https://nookrel.test/mcp",
                Some("en"),
                "req-emg-o",
                Some(now + 730)
            )
            .await,
        Err(ExternalOpsError::TokenRevoked(_))
    ));
    let active_web_sessions: i64 = pool
        .read(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM sessions WHERE session_uid = 'ses-agt-139' AND revoked_at_ms IS NULL",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("count sessions");
    assert_eq!(active_web_sessions, 0);

    // Issuing new token for revoked agent MUST fail with Conflict!
    let issue_revoked = mgmt
        .issue_channel_token(
            "usr-root-139",
            &agent_uid,
            IssueChannelTokenInput {
                channel: "rest".to_owned(),
                project_uid: None,
                label: "nope".to_owned(),
                ttl_days: Some(7),
            },
            "https://nookrel.test",
            "req-iss-rev",
            now + 740,
        )
        .await;
    assert!(matches!(issue_revoked, Err(AgentMgmtError::Conflict(_))));
}

#[tokio::test]
async fn t139_allowlisted_member_maintenance_human_confirm_toctou_and_mcp_parity() {
    let dir = temp_dir("members");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let mgmt = AgentManagementService::new(pool.clone(), creds.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext.clone());
    let projects = ProjectService::new(pool.clone());

    let now = 1_762_100_000_000i64;
    let root_id = seed_human(&pool, "usr-root-m", "rootm", "root_admin", now).await;
    let _padmin_id = seed_human(&pool, "usr-padmin-m", "padminm", "member", now).await;
    let _alice_id = seed_human(&pool, "usr-alice-m", "alicem", "member", now).await;
    let _bob_id = seed_human(&pool, "usr-bob-m", "bobm", "member", now).await;
    let _charlie_id = seed_human(&pool, "usr-charlie-m", "charliem", "member", now).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-m",
            "req-pm",
            CreateProjectInput {
                name: "Member Governance Project".to_owned(),
                description: "Allowlist & human confirmation".to_owned(),
                icon: "users".to_owned(),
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
        .expect("create proj");

    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-padmin-m', 'human', 'project_admin', 1, 1, 1, '', '')",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("make padmin");

    // Agent 1: has explicit `member_manage` + web login + MCP + REST
    let wiz_mgr = mgmt
        .create_agent_wizard(
            "usr-root-m",
            AgentWizardInput {
                display_name: "MemberHelperBot".to_owned(),
                responsibility: "Allowlisted member helper".to_owned(),
                owner_user_uid: "usr-root-m".to_owned(),
                avatar_color: "#2563eb".to_owned(),
                avatar_initials: "MH".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: proj.project_uid.clone(),
                    role: "editor".to_owned(),
                    granted_actions: vec!["tasks".to_owned(), "member_manage".to_owned()],
                    allow_export: false,
                    allow_delete_own: false,
                }],
                web_login_enabled: true,
                web_username: Some("member_bot_web".to_owned()),
                web_password: Some("BotMemberPass!2026".to_owned()),
                rest_enabled: true,
                mcp_enabled: true,
                ttl_days: Some(30),
                approval_policy: "manual_all".to_owned(),
                quota_rpm: 60,
                quota_daily_calls: 1000,
                can_create_project: false,
            },
            "https://nookrel.test",
            "req-wiz-mgr",
            now,
        )
        .await
        .expect("create mgr agent");
    let mgr_uid = wiz_mgr.agent.agent_uid.clone();
    let mgr_mcp_tok = wiz_mgr
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("mgr mcp tok")
        .raw_token_once
        .clone();

    // Agent 2: tasks only (NO member_manage grant)
    let wiz_nomgr = mgmt
        .create_agent_wizard(
            "usr-root-m",
            AgentWizardInput {
                display_name: "TasksOnlyBot".to_owned(),
                responsibility: "Tasks only".to_owned(),
                owner_user_uid: "usr-root-m".to_owned(),
                avatar_color: "#64748b".to_owned(),
                avatar_initials: "TO".to_owned(),
                locale: "en".to_owned(),
                project_grants: vec![AgentProjectGrantInput {
                    project_uid: proj.project_uid.clone(),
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
            "req-wiz-nomgr",
            now,
        )
        .await
        .expect("create nomgr agent");
    let nomgr_uid = wiz_nomgr.agent.agent_uid.clone();
    let nomgr_mcp_tok = wiz_nomgr
        .issued_tokens_once
        .iter()
        .find(|t| t.channel == "mcp")
        .expect("nomgr mcp tok")
        .raw_token_once
        .clone();

    // 1. Policy validation: reject root_admin, project_admin, and agent in allowlist!
    let pol_root = mgmt
        .upsert_member_policy(
            "usr-padmin-m",
            &proj.project_uid,
            UpsertMemberPolicyInput {
                agent_uid: mgr_uid.clone(),
                enabled: true,
                allowed_user_uids: vec!["usr-root-m".to_owned()],
                allowed_roles: vec!["viewer".to_owned()],
                max_members_per_run: 5,
                max_total_managed: 5,
            },
            "req-pol-root",
            now + 10,
        )
        .await;
    assert!(matches!(
        pol_root,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_ROLE_CEILING_EXCEEDED",
            ..
        })
    ));

    let pol_padmin = mgmt
        .upsert_member_policy(
            "usr-padmin-m",
            &proj.project_uid,
            UpsertMemberPolicyInput {
                agent_uid: mgr_uid.clone(),
                enabled: true,
                allowed_user_uids: vec!["usr-padmin-m".to_owned()],
                allowed_roles: vec!["viewer".to_owned()],
                max_members_per_run: 5,
                max_total_managed: 5,
            },
            "req-pol-padmin",
            now + 11,
        )
        .await;
    assert!(matches!(
        pol_padmin,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_ROLE_CEILING_EXCEEDED",
            ..
        })
    ));

    // Configure valid allowlist: alice & bob, editor/viewer, cap = 2
    let pol = mgmt
        .upsert_member_policy(
            "usr-padmin-m",
            &proj.project_uid,
            UpsertMemberPolicyInput {
                agent_uid: mgr_uid.clone(),
                enabled: true,
                allowed_user_uids: vec!["usr-alice-m".to_owned(), "usr-bob-m".to_owned()],
                allowed_roles: vec!["editor".to_owned(), "viewer".to_owned()],
                max_members_per_run: 5,
                max_total_managed: 2,
            },
            "req-pol-ok",
            now + 20,
        )
        .await
        .expect("policy ok");
    assert_eq!(pol.allowed_user_uids.len(), 2);

    // 2. Negative member change requests
    // (a) Agent without member_manage
    assert!(matches!(
        mgmt.request_agent_member_change(
            &nomgr_uid,
            "rest",
            &proj.project_uid,
            RequestMemberChangeInput {
                action: "add_member".to_owned(),
                target_user_uid: "usr-alice-m".to_owned(),
                target_role: "viewer".to_owned(),
                reason: "nope".to_owned(),
            },
            "req-neg-nogrant",
            now + 30
        )
        .await,
        Err(AgentMgmtError::CodedForbidden {
            code: "MEMBER_MANAGE_NOT_GRANTED",
            ..
        })
    ));

    // (b) Off-list user (charlie)
    assert!(matches!(
        mgmt.request_agent_member_change(
            &mgr_uid,
            "rest",
            &proj.project_uid,
            RequestMemberChangeInput {
                action: "add_member".to_owned(),
                target_user_uid: "usr-charlie-m".to_owned(),
                target_role: "viewer".to_owned(),
                reason: "off list".to_owned(),
            },
            "req-neg-offlist",
            now + 31
        )
        .await,
        Err(AgentMgmtError::CodedForbidden {
            code: "MEMBER_NOT_IN_ALLOWLIST",
            ..
        })
    ));

    // (c) Role ceiling escalation (project_admin)
    assert!(matches!(
        mgmt.request_agent_member_change(
            &mgr_uid,
            "rest",
            &proj.project_uid,
            RequestMemberChangeInput {
                action: "add_member".to_owned(),
                target_user_uid: "usr-alice-m".to_owned(),
                target_role: "project_admin".to_owned(),
                reason: "escalate".to_owned(),
            },
            "req-neg-ceil",
            now + 32
        )
        .await,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_ROLE_CEILING_EXCEEDED",
            ..
        })
    ));

    // (d) Self-modify & other-agent target
    assert!(matches!(
        mgmt.request_agent_member_change(
            &mgr_uid,
            "rest",
            &proj.project_uid,
            RequestMemberChangeInput {
                action: "add_member".to_owned(),
                target_user_uid: mgr_uid.clone(),
                target_role: "editor".to_owned(),
                reason: "self".to_owned(),
            },
            "req-neg-self",
            now + 33
        )
        .await,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
            ..
        })
    ));
    assert!(matches!(
        mgmt.request_agent_member_change(
            &mgr_uid,
            "rest",
            &proj.project_uid,
            RequestMemberChangeInput {
                action: "add_member".to_owned(),
                target_user_uid: nomgr_uid.clone(),
                target_role: "editor".to_owned(),
                reason: "other agent".to_owned(),
            },
            "req-neg-other-agt",
            now + 34
        )
        .await,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
            ..
        })
    ));

    // 3. Valid request via REST + ZERO direct write before human confirmation
    let req_alice = mgmt
        .request_agent_member_change(
            &mgr_uid,
            "rest",
            &proj.project_uid,
            RequestMemberChangeInput {
                action: "add_member".to_owned(),
                target_user_uid: "usr-alice-m".to_owned(),
                target_role: "editor".to_owned(),
                reason: "Onboard alice".to_owned(),
            },
            "req-add-alice",
            now + 40,
        )
        .await
        .expect("request alice");
    assert_eq!(req_alice.status, "pending_confirmation");

    let alice_before: i64 = pool
        .read({
            let pid = proj.id;
            move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM project_memberships WHERE project_id = ?1 AND subject_uid = 'usr-alice-m'",
                    params![pid],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("alice before");
    assert_eq!(
        alice_before, 0,
        "must NOT mutate project_memberships before human confirmation"
    );

    // 4. Agent self-approval MUST fail 403 AGENT_SELF_APPROVAL_FORBIDDEN!
    let mgr_web_uid: String = pool
        .read({
            let auid = mgr_uid.clone();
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
        .expect("mgr web uid");
    assert!(matches!(
        mgmt.decide_agent_member_change(
            &mgr_web_uid,
            &req_alice.request_uid,
            DecideMemberChangeInput {
                approve: true,
                note: "self approve".to_owned(),
            },
            "req-self-app",
            now + 45
        )
        .await,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_SELF_APPROVAL_FORBIDDEN",
            ..
        })
    ));

    // 5. Human project_admin approves -> commits membership + writes activity_entries & audit_logs
    let approved = mgmt
        .decide_agent_member_change(
            "usr-padmin-m",
            &req_alice.request_uid,
            DecideMemberChangeInput {
                approve: true,
                note: "Confirmed by project admin".to_owned(),
            },
            "req-human-app",
            now + 50,
        )
        .await
        .expect("human approve");
    assert_eq!(approved.status, "approved");

    let (alice_role, act_cnt, audit_cnt): (String, i64, i64) = pool
        .read({
            let pid = proj.id;
            move |conn| {
                let role: String = conn.query_row(
                    "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = 'usr-alice-m'",
                    params![pid],
                    |r| r.get(0),
                )?;
                let act: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM activity_entries WHERE project_id = ?1 AND action = 'project.member_added_by_agent' AND actor_kind = 'agent'",
                    params![pid],
                    |r| r.get(0),
                )?;
                let aud: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM audit_logs WHERE action = 'agent.member_change_approved' AND outcome = 'allowed'",
                    [],
                    |r| r.get(0),
                )?;
                Ok((role, act, aud))
            }
        })
        .await
        .expect("verify commit");
    assert_eq!(alice_role, "editor");
    assert_eq!(act_cnt, 1);
    assert_eq!(audit_cnt, 1);

    // 6. MCP parity: tools hidden without `member_manage`, visible with `member_manage`,
    //    `request_change` + `list_changes` work & log into `agent_call_logs`!
    let nomgr_caller = mcp
        .authenticate_mcp_bearer(&nomgr_mcp_tok, Some("en"), "req-mcp-nm", Some(now + 60))
        .await
        .expect("auth nomgr mcp");
    let nomgr_tools = mcp
        .list_tools(&nomgr_caller, None, Some(100))
        .await
        .expect("nomgr tools");
    assert!(
        !nomgr_tools
            .tools
            .iter()
            .any(|t| t.name.starts_with("nookrel.projects.members."))
    );
    assert!(matches!(
        mcp.call_tool(
            &nomgr_caller,
            "req-mcp-nm-call",
            "nookrel.projects.members.list_changes",
            json!({ "project_uid": proj.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 61),
        )
        .await,
        Err(ExternalOpsError::Forbidden(_))
    ));

    let mgr_caller = mcp
        .authenticate_mcp_bearer(&mgr_mcp_tok, Some("en"), "req-mcp-m", Some(now + 62))
        .await
        .expect("auth mgr mcp");
    let mgr_tools = mcp
        .list_tools(&mgr_caller, None, Some(100))
        .await
        .expect("mgr tools");
    assert!(
        mgr_tools
            .tools
            .iter()
            .any(|t| t.name == "nookrel.projects.members.request_change")
    );
    assert!(
        mgr_tools
            .tools
            .iter()
            .any(|t| t.name == "nookrel.projects.members.list_changes")
    );

    // Submit bob via MCP (2nd request -> hits cap=2)
    let mcp_req = mcp
        .call_tool(
            &mgr_caller,
            "req-mcp-bob",
            "nookrel.projects.members.request_change",
            json!({
                "project_uid": proj.project_uid,
                "action": "add_member",
                "target_user_uid": "usr-bob-m",
                "target_role": "editor",
                "reason": "Add bob via MCP"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 65),
        )
        .await
        .expect("mcp request bob");
    assert_eq!(mcp_req.structured_content["data"]["channel"], "mcp");
    assert_eq!(
        mcp_req.structured_content["data"]["status"],
        "pending_confirmation"
    );
    let bob_req_uid = mcp_req.structured_content["data"]["request_uid"]
        .as_str()
        .expect("bob req uid")
        .to_owned();

    // 3rd request MUST fail MEMBER_QUOTA_EXCEEDED (cap=2: alice approved + bob pending)!
    let quota_err = mcp
        .call_tool(
            &mgr_caller,
            "req-mcp-quota",
            "nookrel.projects.members.request_change",
            json!({
                "project_uid": proj.project_uid,
                "action": "remove_member",
                "target_user_uid": "usr-alice-m",
                "reason": "Exceed cap"
            }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 66),
        )
        .await;
    assert!(matches!(
        quota_err,
        Err(ExternalOpsError::CodedForbidden {
            code: "MEMBER_QUOTA_EXCEEDED",
            ..
        })
    ));

    let mcp_list = mcp
        .call_tool(
            &mgr_caller,
            "req-mcp-list",
            "nookrel.projects.members.list_changes",
            json!({ "project_uid": proj.project_uid }),
            McpCancelToken::new(),
            |_| {},
            Some(now + 67),
        )
        .await
        .expect("mcp list changes");
    assert_eq!(
        mcp_list.structured_content["data"]["requests"]
            .as_array()
            .expect("requests array")
            .len(),
        2
    );

    // Verify agent_call_logs recorded MCP tool calls!
    let call_logs_cnt: i64 = pool
        .read({
            let auid = mgr_uid.clone();
            move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM agent_call_logs WHERE agent_uid = ?1 AND channel = 'mcp'",
                    params![auid],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("call logs count");
    assert!(call_logs_cnt >= 3);

    // 7. TOCTOU test: if bob is promoted to project_admin BEFORE human approves bob's request,
    //    approval MUST reject with AGENT_ROLE_CEILING_EXCEEDED and NOT downgrade bob!
    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "INSERT OR REPLACE INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-bob-m', 'human', 'project_admin', 1, 1, 1, '', '')",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("promote bob to project_admin");

    let toctou_res = mgmt
        .decide_agent_member_change(
            "usr-padmin-m",
            &bob_req_uid,
            DecideMemberChangeInput {
                approve: true,
                note: "Should fail TOCTOU".to_owned(),
            },
            "req-toctou-bob",
            now + 70,
        )
        .await;
    assert!(matches!(
        toctou_res,
        Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_ROLE_CEILING_EXCEEDED",
            ..
        })
    ));
    let bob_role: String = pool
        .read({
            let pid = proj.id;
            move |conn| {
                conn.query_row(
                    "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = 'usr-bob-m'",
                    params![pid],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("bob role");
    assert_eq!(
        bob_role, "project_admin",
        "project_admin must NEVER be downgraded by TOCTOU"
    );
}
