//! T136 Adapter Tests: OAuth 2.1 + PKCE `S256` + RFC 9728/8414 Metadata + RFC 8707 Audience +
//! Rotating Refresh Token Reuse Detection + Live `user_delegated` vs `independent_service` Ceiling.

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{ExternalChannel, ExternalOpsError, ExternalOpsService};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::mcp_server::{McpCancelToken, McpServerService};
use nookrel_adapters::oauth_service::{
    OAuthAuthorizeDecisionInput, OAuthAuthorizeQuery, OAuthCodeExchangeInput, OAuthError,
    OAuthRefreshExchangeInput, OAuthRegisterClientInput, OAuthService,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_domain::sha256_b64url;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t136-oauth-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_user(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    account_kind: &str,
    team_role: Option<&str>,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let kind = account_kind.to_owned();
    let trole = team_role.map(str::to_owned);
    let now = "1761600000000".to_owned();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t136', 'T136 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'zh-CN', ?4, 'active', ?5, ?5)",
            params![uid, uname, unorm, kind, now],
        )?;
        let id = conn.last_insert_rowid();
        if let Some(role) = trole {
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, ?2, 1, ?3)",
                params![id, role, now],
            )?;
        }
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t136_oauth21_pkce_audience_rotation_reuse_detection_and_live_ceiling() {
    let origin = "https://nookrel.local";
    let expected_aud = "https://nookrel.local/mcp";

    // 1. RFC 9728 & RFC 8414 metadata checks
    let prm = OAuthService::protected_resource_metadata(origin);
    assert_eq!(prm["resource"], expected_aud);
    assert_eq!(prm["authorization_servers"][0], origin);
    assert_eq!(prm["bearer_methods_supported"][0], "header");

    let asm = OAuthService::authorization_server_metadata(origin);
    assert_eq!(asm["issuer"], origin);
    assert_eq!(
        asm["authorization_endpoint"],
        "https://nookrel.local/oauth/authorize"
    );
    assert_eq!(asm["token_endpoint"], "https://nookrel.local/oauth/token");
    assert_eq!(
        asm["registration_endpoint"],
        "https://nookrel.local/oauth/register"
    );
    assert_eq!(
        asm["revocation_endpoint"],
        "https://nookrel.local/oauth/revoke"
    );
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        asm["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );
    assert_eq!(asm["client_id_metadata_document_supported"], json!(true));

    // Setup DB and services
    let dir = temp_dir("flow");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext.clone());
    let oauth = OAuthService::new(pool.clone());

    let now = 1_761_600_000_000i64;
    let owner_id = seed_user(
        &pool,
        "usr-owner-136",
        "owner136",
        "human",
        Some("root_admin"),
    )
    .await;
    let _member_id = seed_user(
        &pool,
        "usr-member-136",
        "member136",
        "human",
        Some("member"),
    )
    .await;
    let _agent_user_id = seed_user(&pool, "usr-agent-136", "agent136", "agent", None).await;

    let proj_a = projects
        .create_blank_project(
            owner_id,
            "usr-owner-136",
            "req-p136",
            CreateProjectInput {
                name: "T136 OAuth Project".to_owned(),
                description: "OAuth MCP test".to_owned(),
                icon: "shield".to_owned(),
                color: "#0f766e".to_owned(),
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

    // Linked MCP agent + independent MCP bearer token
    let bot = agents
        .create_agent(owner_id, "OAuthMcpBot", "MCP OAuth Agent", now)
        .await
        .expect("create bot");
    agents
        .set_api_channels(bot.id, true, true, now)
        .await
        .expect("enable rest+mcp");
    let independent_mcp_tok = creds
        .issue_agent_token(bot.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("issue independent mcp token");

    // Grant both `member136` (human, editor) and `bot` (agent, wildcard) on proj_a
    let pid_a = proj_a.id;
    let bot_uid = bot.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout,
                granted_actions, explicit_deny_actions
             ) VALUES
             (?1, 'usr-member-136', 'human', 'editor', 1, 1, 0, '*', ''),
             (?1, ?2, 'agent', 'agent', 1, 1, 0, '*', '')",
            params![pid_a, bot_uid],
        )?;
        Ok(())
    })
    .await
    .expect("seed memberships");

    // Audit P1: Registering an OAuth client against an agent with mcp_enabled=0 MUST be rejected
    let bot_nomcp = agents
        .create_agent(owner_id, "NoMcpOAuthBot", "No MCP", now)
        .await
        .expect("create bot_nomcp");
    agents
        .set_api_channels(bot_nomcp.id, true, false, now)
        .await
        .expect("enable rest only");
    let nomcp_reg = oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "No MCP Client".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://127.0.0.1:49111/cb".to_owned()],
                allowed_scopes: vec![],
                linked_agent_uid: Some(bot_nomcp.agent_uid.clone()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(nomcp_reg, Err(OAuthError::InvalidRequest(_))));

    // 2. Client registration (dynamic, cimd, invalid redirect_uri rejected)
    let bad_reg = oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: None,
                client_name: "Bad Redirect".to_owned(),
                registration_kind: Some("dynamic".to_owned()),
                redirect_uris: vec!["http://evil.example/cb".to_owned()],
                allowed_scopes: vec![],
                linked_agent_uid: Some(bot.agent_uid.clone()),
            },
            Some(now),
        )
        .await;
    assert!(matches!(bad_reg, Err(OAuthError::InvalidRequest(_))));

    let redirect_uri = "http://127.0.0.1:43210/oauth/callback";
    let client = oauth
        .register_client(
            OAuthRegisterClientInput {
                client_id: Some("https://client.example/mcp-client.json".to_owned()),
                client_name: "External MCP Inspector".to_owned(),
                registration_kind: Some("cimd".to_owned()),
                redirect_uris: vec![redirect_uri.to_owned()],
                allowed_scopes: vec![
                    "mcp:read".to_owned(),
                    "tasks:read".to_owned(),
                    "workbooks:read".to_owned(),
                ],
                linked_agent_uid: Some(bot.agent_uid.clone()),
            },
            Some(now),
        )
        .await
        .expect("register cimd client");
    assert_eq!(client.registration_kind, "cimd");

    // PKCE S256 verifier & challenge
    let verifier = "t136_pkce_verifier_0123456789abcdefghijklmnopqrstuvwxyz_ABCDEF";
    let challenge = sha256_b64url(verifier.as_bytes());

    // 3. Agent account MUST be blocked from approving OAuth consent (403 Forbidden)
    let agent_ctx_err = oauth
        .build_authorize_context(
            "usr-agent-136",
            OAuthAuthorizeQuery {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: Some("st-1".to_owned()),
                code_challenge: challenge.clone(),
                code_challenge_method: "S256".to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            origin,
            Some(now),
        )
        .await;
    assert!(matches!(agent_ctx_err, Err(OAuthError::Forbidden(_))));

    // Exact redirect_uri mismatch & plain PKCE rejected
    let redir_err = oauth
        .build_authorize_context(
            "usr-member-136",
            OAuthAuthorizeQuery {
                client_id: client.client_id.clone(),
                redirect_uri: format!("{redirect_uri}?extra=1"),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: Some("st-2".to_owned()),
                code_challenge: challenge.clone(),
                code_challenge_method: "S256".to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            origin,
            Some(now),
        )
        .await;
    assert!(matches!(redir_err, Err(OAuthError::InvalidRequest(_))));

    let plain_err = oauth
        .build_authorize_context(
            "usr-member-136",
            OAuthAuthorizeQuery {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: None,
                code_challenge: challenge.clone(),
                code_challenge_method: "plain".to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            origin,
            Some(now),
        )
        .await;
    assert!(matches!(plain_err, Err(OAuthError::InvalidRequest(_))));

    // Valid consent context for human member
    let ctx = oauth
        .build_authorize_context(
            "usr-member-136",
            OAuthAuthorizeQuery {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: Some("state-xyz".to_owned()),
                code_challenge: challenge.clone(),
                code_challenge_method: "S256".to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            origin,
            Some(now),
        )
        .await
        .expect("valid authorize context");
    assert_eq!(ctx.identity_mode, "user_delegated");
    assert_eq!(ctx.available_projects.len(), 1);
    assert_eq!(ctx.available_projects[0].project_uid, proj_a.project_uid);

    // Human denies first
    let denied = oauth
        .decide_authorization(
            "usr-member-136",
            "req-deny-136",
            OAuthAuthorizeDecisionInput {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: Some("state-deny".to_owned()),
                code_challenge: challenge.clone(),
                code_challenge_method: "S256".to_owned(),
                resource: Some(expected_aud.to_owned()),
                project_uids: None,
                decision: "deny".to_owned(),
            },
            origin,
            Some(now),
        )
        .await
        .expect("deny decision");
    assert_eq!(denied.decision, "denied");
    assert_eq!(denied.error.as_deref(), Some("access_denied"));
    assert!(denied.redirect_url.contains("error=access_denied"));

    // Human approves -> single-use code
    let approved = oauth
        .decide_authorization(
            "usr-member-136",
            "req-approve-136",
            OAuthAuthorizeDecisionInput {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read tasks:read".to_owned()),
                state: Some("state-ok".to_owned()),
                code_challenge: challenge.clone(),
                code_challenge_method: "S256".to_owned(),
                resource: Some(expected_aud.to_owned()),
                project_uids: Some(vec![proj_a.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            origin,
            Some(now),
        )
        .await
        .expect("approve decision");
    assert_eq!(approved.decision, "approved");
    let raw_code = approved.code.clone().expect("auth code");
    assert!(raw_code.starts_with("nko_code_"));

    // 4. Exchange failures: wrong PKCE verifier, wrong redirect_uri, wrong resource
    let bad_pkce = oauth
        .exchange_authorization_code(
            "req-bad-pkce",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: raw_code.clone(),
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: "wrong_verifier_0123456789abcdefghijklmnopqrstuvwxyz_WRONG"
                    .to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 1000),
        )
        .await;
    assert!(matches!(bad_pkce, Err(OAuthError::InvalidGrant(_))));

    let bad_aud_exch = oauth
        .exchange_authorization_code(
            "req-bad-aud-exch",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: raw_code.clone(),
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some("https://other.example/mcp".to_owned()),
            },
            Some(now + 1000),
        )
        .await;
    assert!(matches!(bad_aud_exch, Err(OAuthError::InvalidTarget(_))));

    // Valid code exchange
    let tok1 = oauth
        .exchange_authorization_code(
            "req-exch-ok",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: raw_code.clone(),
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 2000),
        )
        .await
        .expect("code exchange");
    assert!(tok1.access_token.starts_with("nko_at_"));
    assert!(tok1.refresh_token.starts_with("nko_rt_"));
    assert_eq!(tok1.identity_mode, "user_delegated");
    assert_eq!(tok1.resource, expected_aud);

    // Replaying same single-use code MUST fail!
    let replay_code = oauth
        .exchange_authorization_code(
            "req-replay-code",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: raw_code,
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 3000),
        )
        .await;
    assert!(matches!(replay_code, Err(OAuthError::InvalidGrant(_))));

    // 5. Audience binding + dual identity separation on MCP
    let wrong_aud_err = mcp
        .authenticate_mcp_token(
            &tok1.access_token,
            "https://wrong-host.example/mcp",
            Some("en"),
            "req-wrong-aud",
            Some(now + 4000),
        )
        .await;
    assert!(matches!(
        wrong_aud_err,
        Err(ExternalOpsError::InvalidAudience(_))
    ));
    if let Err(e) = wrong_aud_err {
        let (st, payload) = e.to_api_payload(nookrel_contracts::Locale::En, "req-wrong-aud");
        assert_eq!(st, 403);
        assert_eq!(payload.code, "INVALID_AUDIENCE");
    }

    let delegated_caller = mcp
        .authenticate_mcp_token(
            &tok1.access_token,
            expected_aud,
            Some("en"),
            "req-auth-dlg",
            Some(now + 5000),
        )
        .await
        .expect("auth delegated caller");
    assert_eq!(delegated_caller.identity_mode, "user_delegated");
    assert_eq!(
        delegated_caller.delegated_user_uid.as_deref(),
        Some("usr-member-136")
    );

    let service_caller = mcp
        .authenticate_mcp_token(
            &independent_mcp_tok.raw_token_once,
            expected_aud,
            Some("en"),
            "req-auth-svc",
            Some(now + 5000),
        )
        .await
        .expect("auth independent service caller");
    assert_eq!(service_caller.identity_mode, "independent_service");
    assert_eq!(service_caller.delegated_user_uid, None);

    // Scope narrowing: `mcp:read tasks:read` shows tasks_probe & HIDES workbooks_probe!
    let dlg_tools = mcp
        .list_tools_at(&delegated_caller, None, None, Some(now + 6000))
        .await
        .expect("list delegated tools");
    let dlg_names: Vec<&str> = dlg_tools.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(dlg_names.contains(&"nookrel.diag.progress_probe"));
    assert!(dlg_names.contains(&"nookrel.diag.projects_scope"));
    assert!(dlg_names.contains(&"nookrel.diag.tasks_probe"));
    assert!(!dlg_names.contains(&"nookrel.diag.workbooks_probe"));
    assert!(!dlg_names.contains(&"nookrel.diag.tables_probe"));

    // Direct call to hidden workbooks_probe fails Forbidden
    let denied_wb = mcp
        .call_tool(
            &delegated_caller,
            "req-call-wb-denied",
            "nookrel.diag.workbooks_probe",
            json!({}),
            McpCancelToken::new(),
            |_| {},
            Some(now + 6500),
        )
        .await;
    assert!(matches!(denied_wb, Err(ExternalOpsError::Forbidden(_))));

    // Allowed calls tag user_delegated vs independent_service distinctly in structuredContent & audit_logs
    let out_dlg = mcp
        .call_tool(
            &delegated_caller,
            "req-call-dlg-ok",
            "nookrel.diag.tasks_probe",
            json!({}),
            McpCancelToken::new(),
            |_| {},
            Some(now + 7000),
        )
        .await
        .expect("delegated tasks_probe");
    assert_eq!(
        out_dlg.structured_content["identity_mode"],
        "user_delegated"
    );
    assert_eq!(
        out_dlg.structured_content["delegated_user_uid"],
        "usr-member-136"
    );

    let out_svc = mcp
        .call_tool(
            &service_caller,
            "req-call-svc-ok",
            "nookrel.diag.tasks_probe",
            json!({}),
            McpCancelToken::new(),
            |_| {},
            Some(now + 7500),
        )
        .await
        .expect("service tasks_probe");
    assert_eq!(
        out_svc.structured_content["identity_mode"],
        "independent_service"
    );
    assert!(out_svc.structured_content["delegated_user_uid"].is_null());

    // 6. LIVE delegator ceiling: remove member136 from proj_a -> IMMEDIATE denial without token expiry!
    pool.write(move |conn| {
        conn.execute(
            "DELETE FROM project_memberships
             WHERE project_id = ?1 AND subject_uid = 'usr-member-136' AND subject_kind = 'human'",
            params![pid_a],
        )?;
        Ok(())
    })
    .await
    .expect("remove delegator from project");

    let tools_after_drop = mcp
        .list_tools_at(&delegated_caller, None, None, Some(now + 8000))
        .await
        .expect("list tools after delegator removed");
    let names_after_drop: Vec<&str> = tools_after_drop
        .tools
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert!(!names_after_drop.contains(&"nookrel.diag.tasks_probe"));
    assert!(!names_after_drop.contains(&"nookrel.diag.projects_scope"));

    let call_after_drop = mcp
        .call_tool(
            &delegated_caller,
            "req-call-after-drop",
            "nookrel.diag.tasks_probe",
            json!({}),
            McpCancelToken::new(),
            |_| {},
            Some(now + 8500),
        )
        .await;
    assert!(matches!(
        call_after_drop,
        Err(ExternalOpsError::Forbidden(_))
    ));

    // Meanwhile independent_service token is unaffected!
    let svc_still_ok = mcp
        .call_tool(
            &service_caller,
            "req-svc-still-ok",
            "nookrel.diag.tasks_probe",
            json!({}),
            McpCancelToken::new(),
            |_| {},
            Some(now + 8600),
        )
        .await;
    assert!(svc_still_ok.is_ok());

    // Re-add member136, then suspend member136 -> IMMEDIATE TokenRevoked!
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout,
                granted_actions, explicit_deny_actions
             ) VALUES (?1, 'usr-member-136', 'human', 'editor', 1, 1, 0, '*', '')",
            params![pid_a],
        )?;
        conn.execute(
            "UPDATE users SET status = 'suspended' WHERE user_uid = 'usr-member-136'",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("suspend delegator");

    let suspended_err = mcp
        .authenticate_mcp_token(
            &tok1.access_token,
            expected_aud,
            Some("en"),
            "req-susp",
            Some(now + 9000),
        )
        .await;
    assert!(matches!(
        suspended_err,
        Err(ExternalOpsError::TokenRevoked(_))
    ));

    // Reactivate member136 so refresh rotation can proceed
    pool.write(|conn| {
        conn.execute(
            "UPDATE users SET status = 'active' WHERE user_uid = 'usr-member-136'",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("reactivate delegator");

    // 7. Refresh token rotation + REUSE DETECTION family revocation!
    let tok2 = oauth
        .rotate_refresh_token(
            "req-rot-1",
            OAuthRefreshExchangeInput {
                client_id: client.client_id.clone(),
                refresh_token: tok1.refresh_token.clone(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 10_000),
        )
        .await
        .expect("rotate refresh token");
    assert_ne!(tok2.access_token, tok1.access_token);
    assert_ne!(tok2.refresh_token, tok1.refresh_token);
    assert_eq!(tok2.delegation_uid, tok1.delegation_uid);

    // New access token works
    assert!(
        mcp.authenticate_mcp_token(
            &tok2.access_token,
            expected_aud,
            Some("en"),
            "req-at2-ok",
            Some(now + 11_000),
        )
        .await
        .is_ok()
    );

    // REUSE ATTACK: replay old tok1.refresh_token -> revokes ENTIRE family & parent delegation!
    let reuse_err = oauth
        .rotate_refresh_token(
            "req-reuse-attack",
            OAuthRefreshExchangeInput {
                client_id: client.client_id.clone(),
                refresh_token: tok1.refresh_token.clone(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 12_000),
        )
        .await;
    assert!(matches!(reuse_err, Err(OAuthError::InvalidGrant(_))));

    // Both tok2.access_token AND tok2.refresh_token MUST be revoked immediately!
    let at2_dead = mcp
        .authenticate_mcp_token(
            &tok2.access_token,
            expected_aud,
            Some("en"),
            "req-at2-dead",
            Some(now + 13_000),
        )
        .await;
    assert!(matches!(at2_dead, Err(ExternalOpsError::TokenRevoked(_))));

    let rt2_dead = oauth
        .rotate_refresh_token(
            "req-rt2-dead",
            OAuthRefreshExchangeInput {
                client_id: client.client_id.clone(),
                refresh_token: tok2.refresh_token.clone(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 13_500),
        )
        .await;
    assert!(matches!(rt2_dead, Err(OAuthError::InvalidGrant(_))));

    // Delegation list shows revoked with reason `refresh_token_reuse_detected`
    let dlgs = oauth
        .list_delegations_for_human("usr-member-136", Some(now + 14_000))
        .await
        .expect("list delegations");
    assert_eq!(dlgs.len(), 1);
    assert_eq!(dlgs[0].status, "revoked");
    assert_eq!(dlgs[0].revoke_reason, "refresh_token_reuse_detected");

    // 8. Second delegation -> manual revoke_delegation + RFC 7009 revoke_token
    let approved2 = oauth
        .decide_authorization(
            "usr-member-136",
            "req-approve-2",
            OAuthAuthorizeDecisionInput {
                client_id: client.client_id.clone(),
                redirect_uri: redirect_uri.to_owned(),
                response_type: "code".to_owned(),
                scope: Some("mcp:read".to_owned()),
                state: None,
                code_challenge: challenge,
                code_challenge_method: "S256".to_owned(),
                resource: Some(expected_aud.to_owned()),
                project_uids: Some(vec![proj_a.project_uid.clone()]),
                decision: "approve".to_owned(),
            },
            origin,
            Some(now + 15_000),
        )
        .await
        .expect("approve 2");
    let tok3 = oauth
        .exchange_authorization_code(
            "req-exch-2",
            OAuthCodeExchangeInput {
                client_id: client.client_id.clone(),
                code: approved2.code.expect("code 2"),
                redirect_uri: redirect_uri.to_owned(),
                code_verifier: verifier.to_owned(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 16_000),
        )
        .await
        .expect("exchange 2");
    // Audit P1: Presenting an OAuth `nko_at_*` token to ExternalChannel::Rest MUST fail with ChannelMismatch
    let rest_oauth_err = ext
        .verify_channel_caller(
            &tok3.access_token,
            ExternalChannel::Rest,
            Some("en"),
            "req-oauth-on-rest",
            Some(now + 16_500),
        )
        .await;
    assert!(matches!(
        rest_oauth_err,
        Err(ExternalOpsError::ChannelMismatch { .. })
    ));

    assert!(
        oauth
            .revoke_token(
                "req-rfc7009",
                &tok3.access_token,
                Some("usr-member-136"),
                Some(now + 17_000)
            )
            .await
            .expect("revoke access token")
    );
    let rev_view = oauth
        .revoke_delegation(
            "usr-member-136",
            "req-rev-dlg",
            &tok3.delegation_uid,
            "manual_cleanup",
            Some(now + 18_000),
        )
        .await
        .expect("revoke delegation");
    assert_eq!(rev_view.status, "revoked");
    assert_eq!(rev_view.revoke_reason, "manual_cleanup");

    // Audit P2: Presenting a refresh token from a manually-revoked delegation must fail AND preserve revoke_reason
    let dead_rt = oauth
        .rotate_refresh_token(
            "req-rt-after-manual-rev",
            OAuthRefreshExchangeInput {
                client_id: client.client_id.clone(),
                refresh_token: tok3.refresh_token.clone(),
                resource: Some(expected_aud.to_owned()),
            },
            Some(now + 18_500),
        )
        .await;
    assert!(matches!(dead_rt, Err(OAuthError::InvalidGrant(_))));
    let dlgs_after = oauth
        .list_delegations_for_human("usr-member-136", Some(now + 18_600))
        .await
        .expect("list delegations after dead rt");
    let d3 = dlgs_after
        .iter()
        .find(|d| d.delegation_uid == tok3.delegation_uid)
        .expect("tok3 delegation");
    assert_eq!(d3.revoke_reason, "manual_cleanup");

    // Verify audit trail captured reuse detection & distinct identity modes
    let (reuse_audits, dlg_audits, svc_audits): (i64, i64, i64) = pool
        .read(|conn| {
            let r1: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'oauth.refresh_reuse_detected'",
                [],
                |r| r.get(0),
            )?;
            let r2: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs
                 WHERE action = 'mcp.tool_called' AND detail LIKE '%identity_mode=user_delegated%'",
                [],
                |r| r.get(0),
            )?;
            let r3: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs
                 WHERE action = 'mcp.tool_called' AND detail LIKE '%identity_mode=independent_service%'",
                [],
                |r| r.get(0),
            )?;
            Ok((r1, r2, r3))
        })
        .await
        .expect("audit counts");
    assert!(
        reuse_audits >= 1,
        "expected oauth.refresh_reuse_detected audit"
    );
    assert!(
        dlg_audits >= 1,
        "expected user_delegated mcp.tool_called audit"
    );
    assert!(
        svc_audits >= 1,
        "expected independent_service mcp.tool_called audit"
    );

    let _ = fs::remove_dir_all(&dir);
}
