use nookrel_adapters::agent_identity::{AgentError, AgentIdentityService};
use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::authz::{Action, AuthzDecision, ProjectAuthzService, evaluate_policy};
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
