use nookrel_adapters::account_recovery::{
    AccountRecoveryService, MailTemplateKind, RecoveryError, SmtpConfig, render_bilingual_mail,
    send_smtp_mail,
};
use nookrel_adapters::agent_identity::{AgentError, AgentIdentityService};
use nookrel_adapters::auth::{AuthError, AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::authz::{
    Action, AuthzDecision, PolicyFlags, ProjectRole, SubjectContext, evaluate_policy,
};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::observability::redact_secrets;
use nookrel_adapters::onboarding::OnboardingService;
use nookrel_adapters::outbound::{
    ApprovedTarget, OutboundError, OutboundPolicy, validate_outbound_target,
};
use nookrel_adapters::queue::{EnqueueRequest, JobQueue};
use nookrel_adapters::session::{SessionError, SessionService};
use nookrel_adapters::versioning::VersioningService;
use std::collections::HashSet;
use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-audit-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn audit_ssrf_ipv4_mapped_ipv6_and_url_parser_differentials() {
    let policy = OutboundPolicy {
        approved_targets: vec![ApprovedTarget {
            host: "api.approved.test".to_owned(),
            port: 443,
            allow_http: false,
            allow_private_ip: false,
        }],
        max_redirects: 2,
    };

    // IPv4-mapped IPv6 cloud metadata MUST be blocked unconditionally
    let mapped_meta: IpAddr = "::ffff:169.254.169.254".parse().unwrap();
    assert_eq!(
        validate_outbound_target("https://api.approved.test/v1", &[mapped_meta], &policy),
        Err(OutboundError::MetadataEndpointForbidden(mapped_meta))
    );

    // IPv4-mapped IPv6 loopback/private MUST be blocked
    let mapped_loop: IpAddr = "::ffff:127.0.0.1".parse().unwrap();
    assert_eq!(
        validate_outbound_target("https://api.approved.test/v1", &[mapped_loop], &policy),
        Err(OutboundError::PrivateIpForbidden(mapped_loop))
    );

    // Query string on approved host works cleanly
    let pub_ip: IpAddr = "93.184.216.34".parse().unwrap();
    assert!(
        validate_outbound_target("https://api.approved.test?foo=1", &[pub_ip], &policy).is_ok()
    );

    // Backslash authority differential MUST be rejected
    assert!(matches!(
        validate_outbound_target("https://evil.test\\@api.approved.test/", &[pub_ip], &policy),
        Err(OutboundError::InvalidUrl(_))
    ));

    // Trailing garbage after IPv6 bracket MUST be rejected
    assert!(matches!(
        validate_outbound_target("https://[::1]evil.test/", &[pub_ip], &policy),
        Err(OutboundError::InvalidUrl(_))
    ));
}

#[test]
fn audit_observability_redacts_json_cookies_and_nookrel_tokens() {
    let raw = r#"{"password":"MySecret123"} Cookie: __Host-nookrel_session=nks_deadbeef Basic dXNlcjpwYXNz nkr-rec-abc123"#;
    let clean = redact_secrets(raw);
    assert!(!clean.contains("MySecret123"));
    assert!(!clean.contains("nks_deadbeef"));
    assert!(!clean.contains("dXNlcjpwYXNz"));
    assert!(!clean.contains("nkr-rec-abc123"));
}

#[test]
fn audit_agent_rbac_role_ceiling_cannot_be_bypassed() {
    let mut escalated_agent = SubjectContext {
        subject_uid: "agt-1".to_owned(),
        is_active: true,
        is_agent: true,
        is_root_admin: true,
        can_create_project: true,
        project_role: Some(ProjectRole::ProjectAdmin),
        explicit_denies: HashSet::new(),
        flags: PolicyFlags::default(),
    };
    assert!(matches!(
        evaluate_policy(&escalated_agent, Action::CreateProject),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&escalated_agent, Action::EditContent),
        AuthzDecision::Deny(_)
    ));
    assert!(matches!(
        evaluate_policy(&escalated_agent, Action::ViewProject),
        AuthzDecision::Deny(_)
    ));
    escalated_agent
        .flags
        .agent_granted_actions
        .insert(Action::ViewProject);
    assert_eq!(
        evaluate_policy(&escalated_agent, Action::ViewProject),
        AuthzDecision::Allow
    );
}

#[tokio::test]
async fn audit_lockout_switch_idor_smtp_crlf_agent_disable_and_version_diff() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("audit.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let limiter = LoginRateLimiter::new(RateLimitConfig {
        window_ms: 60_000,
        max_account_failures: 2,
        max_ip_failures: 100,
        lockout_ms: 60_000,
    });
    let auth = AuthService::new(pool.clone(), hasher.clone(), limiter)
        .await
        .unwrap();
    let sessions = SessionService::new(pool.clone(), true);
    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-audit"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-audit".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "owner_aud".to_owned(),
            admin_email: Some("owner@audit.test".to_owned()),
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher.clone());
    let _bob = onb
        .admin_create_user(
            init.admin_user.id,
            "c-bob",
            "bob_aud",
            Some("bob@audit.test"),
            "BobPassword#2026",
            "member",
            Some("en"),
        )
        .await
        .unwrap();

    // 1. Account lockout cannot be bypassed by switching username -> bound email!
    assert_eq!(
        auth.authenticate("f1", "bob_aud", "wrong1", "10.0.0.1", 1_000)
            .await,
        Err(AuthError::InvalidCredentials)
    );
    assert_eq!(
        auth.authenticate("f2", "bob_aud", "wrong2", "10.0.0.1", 1_100)
            .await,
        Err(AuthError::InvalidCredentials)
    );
    assert!(matches!(
        auth.authenticate(
            "f3",
            "bob@audit.test",
            "BobPassword#2026",
            "10.0.0.1",
            1_200
        )
        .await,
        Err(AuthError::RateLimited { .. })
    ));

    // 2. change_password IDOR rejected (Bob cannot change Owner's password using Bob's credentials)
    let rec = AccountRecoveryService::new(pool.clone(), hasher.clone(), sessions.clone(), None);
    assert_eq!(
        rec.change_password(
            &auth,
            init.admin_user.id,
            "bob_aud",
            "idor-1",
            "BobPassword#2026",
            "HackedPass#2026",
            "10.0.0.2",
            70_000,
        )
        .await,
        Err(RecoveryError::Forbidden)
    );

    // 3. SMTP CRLF header injection rejected
    #[allow(clippy::needless_update)]
    let smtp = SmtpConfig {
        host: "127.0.0.1".to_owned(),
        port: 1025,
        from_addr: "no-reply@nookrel.local".to_owned(),
        base_url: "http://127.0.0.1".to_owned(),
        ..Default::default()
    };
    let mail = render_bilingual_mail(MailTemplateKind::Invite, Some("en"), "http://x", 10);
    assert!(matches!(
        send_smtp_mail(&smtp, "victim@test\r\nRCPT TO:<evil@test>", &mail).await,
        Err(RecoveryError::Smtp(_))
    ));

    // 4. Disabled Agent web account cannot authenticate even directly via AuthService!
    let agents = AgentIdentityService::new(pool.clone(), hasher.clone(), sessions.clone());
    let ag = agents
        .create_agent(init.admin_user.id, "BotAud", "Audit", 71_000)
        .await
        .unwrap();
    agents
        .enable_web_account(ag.id, "bot_aud_web", "BotWebPass#2026", 71_100)
        .await
        .unwrap();
    agents.disable_web_account(ag.id, 71_200).await.unwrap();
    assert_eq!(
        auth.authenticate(
            "ag-direct",
            "bot_aud_web",
            "BotWebPass#2026",
            "10.0.0.3",
            71_300
        )
        .await,
        Err(AuthError::InvalidCredentials)
    );
    assert_eq!(
        agents
            .login_agent_web(
                &auth,
                ag.id,
                "ag-web",
                "bot_aud_web",
                "BotWebPass#2026",
                "Browser",
                "10.0.0.3",
                71_400
            )
            .await,
        Err(AgentError::WebLoginDisabled)
    );

    // 5. auth_generation mismatch invalidates session in validate_session
    let own_ses = sessions
        .login_create_session(
            &auth,
            "l-own",
            "owner_aud",
            "OwnerPassword#2026",
            "Laptop",
            "10.0.0.4",
            None,
            72_000,
            600_000,
        )
        .await
        .unwrap();
    let gov = GovernanceService::new(pool.clone(), hasher.clone(), sessions.clone(), &dir);
    fs::write(gov.host_recovery_permit_path(), "permit\n").unwrap();
    gov.local_owner_recover(
        "rec-1",
        init.admin_user.id,
        &init.recovery_credential_once,
        "RecoveredPass#2026",
        73_000,
    )
    .await
    .unwrap();
    assert_eq!(
        sessions.validate_session(&own_ses.raw_token, 73_100).await,
        Err(SessionError::InvalidSession)
    );

    // 6. Expired job lease at max_attempts moves to dead_letter instead of infinite retry loop
    let queue = JobQueue::new(pool.clone());
    let (jid, _) = queue
        .enqueue(
            EnqueueRequest {
                kind: "crash_job".to_owned(),
                priority: 1,
                idempotency_key: None,
                payload_json: "{}".to_owned(),
                run_after_ms: 80_000,
                max_attempts: 1,
            },
            80_000,
        )
        .await
        .unwrap();
    let _c = queue
        .claim_next("w1", 80_000, 1_000)
        .await
        .unwrap()
        .unwrap();
    // Lease expires at 81_000 -> next claim_next dead-letters it instead of reclaiming forever!
    assert!(
        queue
            .claim_next("w2", 82_000, 1_000)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(queue.get_job(&jid).await.unwrap().status, "dead_letter");

    // 7. LCS diff_versions detects duplicate-line addition accurately
    let ed = EditLockService::new(pool.clone());
    let ver = VersioningService::new(pool.clone());
    ed.seed_synthetic_resource("doc:lcs", "LCS", "init", "u1", 89_000)
        .await
        .unwrap();
    let v1 = ver
        .save_version("doc:lcs", "a\nb\n", "u1", Some("v1"), 90_000)
        .await
        .unwrap();
    let v2 = ver
        .save_version("doc:lcs", "a\nb\na\n", "u1", Some("v2"), 96_000)
        .await
        .unwrap();
    let diff = ver.diff_versions("doc:lcs", v1, v2).await.unwrap();
    assert_eq!(diff.added_lines, vec!["a".to_owned()]);
    assert!(diff.removed_lines.is_empty());

    let _ = fs::remove_dir_all(&dir);
}
