use nookrel_adapters::agent_identity::{AgentError, AgentIdentityService};
use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::authz::{
    Action, AuthzDecision, ProjectAuthzService, ProjectRole, agent_membership_allows_project_view,
    evaluate_policy, resolve_effective_membership_subject,
    resolve_effective_membership_subject_by_user_id,
};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::session::{SessionError, SessionService};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t023-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_and_c02_agent_default_web_disabled_dedicated_login_and_no_root_admin() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("agent.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t023"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t023".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "human_owner".to_owned(),
            admin_email: None,
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions.clone());

    // 1. Create Agent bound to human owner -> all channels OFF by default
    let ag = agents
        .create_agent(
            init.admin_user.id,
            "Billing Assistant",
            "Reconcile monthly invoices",
            1_000,
        )
        .await
        .unwrap();
    assert!(!ag.web_login_enabled);
    assert!(!ag.rest_enabled);
    assert!(!ag.mcp_enabled);

    // 2. Default web login attempt MUST fail with WebLoginDisabled
    assert_eq!(
        agents
            .login_agent_web(
                &auth,
                ag.id,
                "try-default-web",
                "agent_billing",
                "DedicatedAgentPass#2026",
                "Browser",
                "10.0.0.1",
                1_100,
            )
            .await,
        Err(AgentError::WebLoginDisabled)
    );

    // 3. Enable dedicated web account -> login succeeds, principal stays `agent`, cannot be root_admin!
    let web_user_id = agents
        .enable_web_account(ag.id, "agent_billing", "DedicatedAgentPass#2026", 2_000)
        .await
        .unwrap();
    let ses = agents
        .login_agent_web(
            &auth,
            ag.id,
            "agent-web-ok",
            "agent_billing",
            "DedicatedAgentPass#2026",
            "Headless-Web",
            "10.0.0.2",
            2_500,
        )
        .await
        .unwrap();
    assert_eq!(ses.principal.account_kind, "agent");

    let authz = ProjectAuthzService::new(pool.clone());
    let ctx = authz.load_human_context(web_user_id, None).await.unwrap();
    assert!(ctx.is_agent);
    assert!(!ctx.is_root_admin);
    assert!(matches!(
        evaluate_policy(&ctx, Action::ConfigureGlobalSecretsBackup),
        AuthzDecision::Deny(_)
    ));

    // 3b. Positive & negative Browser Agent project_memberships resolution (T160 regression):
    // Browser Agent web_user_uid (`usr-...` / `agtusr-...`) resolves to `agents.agent_uid`
    // while keeping `is_agent = true` and preserving explicit denies / ungranted ceilings.
    let p_auth = authz
        .create_project(init.admin_user.id, "Agent Auth Project", 2_600)
        .await
        .unwrap();
    let p_unauth = authz
        .create_project(init.admin_user.id, "Agent Unauth Project", 2_610)
        .await
        .unwrap();
    let p_denied = authz
        .create_project(init.admin_user.id, "Agent Denied Project", 2_620)
        .await
        .unwrap();
    let p_ungranted = authz
        .create_project(init.admin_user.id, "Agent Ungranted Project", 2_630)
        .await
        .unwrap();

    // Grant wizard-style editor + granular categories on p_auth under ag.agent_uid
    let ag_uid_db = ag.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role, explicit_deny_actions, granted_actions
             ) VALUES (?1, ?2, 'agent', 'editor', '', 'docs,tasks')",
            rusqlite::params![p_auth.id, ag_uid_db],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    // Explicitly deny view_project on p_denied
    authz
        .set_project_member(
            p_denied.id,
            &ag.agent_uid,
            "agent",
            ProjectRole::Agent,
            &[Action::ViewProject],
        )
        .await
        .unwrap();
    // Ungranted agent row on p_ungranted (empty granted_actions)
    authz
        .set_project_member(
            p_ungranted.id,
            &ag.agent_uid,
            "agent",
            ProjectRole::Agent,
            &[],
        )
        .await
        .unwrap();

    // Verify canonical helper resolution
    let expected_ag_uid = ag.agent_uid.clone();
    let web_uid = ses.principal.user_uid.clone();
    let admin_uid = init.admin_user.user_uid.clone();
    pool.read(move |conn| {
        let (eff_ag, is_ag) = resolve_effective_membership_subject(conn, &web_uid)?;
        assert_eq!(eff_ag, expected_ag_uid);
        assert!(is_ag);
        let by_id = resolve_effective_membership_subject_by_user_id(conn, web_user_id)?;
        assert_eq!(by_id, Some((expected_ag_uid.clone(), true)));
        let (eff_human, is_human_ag) = resolve_effective_membership_subject(conn, &admin_uid)?;
        assert_eq!(eff_human, admin_uid);
        assert!(!is_human_ag);
        Ok(())
    })
    .await
    .unwrap();

    // Verify helper view-grant alignment with agents/wizard & explicit deny
    assert!(agent_membership_allows_project_view(
        "editor",
        "",
        "docs,tasks"
    ));
    assert!(agent_membership_allows_project_view("viewer", "", ""));
    assert!(agent_membership_allows_project_view("agent", "", "read"));
    assert!(!agent_membership_allows_project_view(
        "editor",
        "view_project",
        "docs,tasks"
    ));
    assert!(!agent_membership_allows_project_view("agent", "", ""));

    // Verify load_human_context resolves authorized membership and blocks unauthorized/denied/ungranted
    let ctx_auth = authz
        .load_human_context(web_user_id, Some(p_auth.id))
        .await
        .unwrap();
    assert!(ctx_auth.is_agent);
    assert!(ctx_auth.project_role.is_some());
    assert_eq!(
        evaluate_policy(&ctx_auth, Action::ViewProject),
        AuthzDecision::Allow
    );
    assert!(matches!(
        evaluate_policy(&ctx_auth, Action::ArchiveDeleteProject),
        AuthzDecision::Deny(_)
    ));

    let ctx_unauth = authz
        .load_human_context(web_user_id, Some(p_unauth.id))
        .await
        .unwrap();
    assert!(ctx_unauth.project_role.is_none());
    assert!(matches!(
        evaluate_policy(&ctx_unauth, Action::ViewProject),
        AuthzDecision::Deny(_)
    ));

    let ctx_denied = authz
        .load_human_context(web_user_id, Some(p_denied.id))
        .await
        .unwrap();
    assert!(matches!(
        evaluate_policy(&ctx_denied, Action::ViewProject),
        AuthzDecision::Deny("explicit_deny")
    ));

    let ctx_ungranted = authz
        .load_human_context(web_user_id, Some(p_ungranted.id))
        .await
        .unwrap();
    assert!(matches!(
        evaluate_policy(&ctx_ungranted, Action::ViewProject),
        AuthzDecision::Deny("agent_not_granted")
    ));

    // Attempting to promote Agent to root_admin is unconditionally rejected
    assert_eq!(
        agents
            .attempt_promote_to_root_admin(ag.id, "try-escalate")
            .await,
        Err(AgentError::AgentCannotBeRootAdmin)
    );

    // 4. Disabling web switch immediately revokes existing Agent web session & blocks future login
    agents.disable_web_account(ag.id, 3_000).await.unwrap();
    assert_eq!(
        sessions.validate_session(&ses.raw_token, 3_100).await,
        Err(SessionError::InvalidSession)
    );
    assert_eq!(
        agents
            .login_agent_web(
                &auth,
                ag.id,
                "try-after-disable",
                "agent_billing",
                "DedicatedAgentPass#2026",
                "Headless-Web",
                "10.0.0.2",
                3_200,
            )
            .await,
        Err(AgentError::WebLoginDisabled)
    );

    let _ = fs::remove_dir_all(&dir);
}
