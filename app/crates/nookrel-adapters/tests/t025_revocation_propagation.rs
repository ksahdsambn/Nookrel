use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::authz::{Action, ProjectAuthzService, ProjectRole};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::onboarding::OnboardingService;
use nookrel_adapters::queue::{EnqueueRequest, JobQueue};
use nookrel_adapters::revocation_guard::{RevocationError, RevocationGuard};
use nookrel_adapters::session::SessionService;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t025-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_and_c02_revocation_propagates_to_sessions_tokens_and_claimed_jobs() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("rev.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);
    let authz = ProjectAuthzService::new(pool.clone());
    let creds = CredentialService::new(pool.clone());
    let guard = RevocationGuard::new(pool.clone(), authz.clone(), sessions.clone(), creds.clone());
    let queue = JobQueue::new(pool.clone());

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t025"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t025".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "owner_t025".to_owned(),
            admin_email: None,
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher.clone());
    let editor = onb
        .admin_create_user(
            init.admin_user.id,
            "mk-ed",
            "ed_rev",
            None,
            "EditorPass#2026",
            "member",
            Some("zh-CN"),
        )
        .await
        .unwrap();
    let p1 = authz
        .create_project(init.admin_user.id, "SecretProj", 1_000)
        .await
        .unwrap();
    authz
        .set_project_member(p1.id, &editor.user_uid, "human", ProjectRole::Editor, &[])
        .await
        .unwrap();

    // 1. Editor logs in and has valid session access + enqueues a background job
    let ses = sessions
        .login_create_session(
            &auth,
            "l-ed",
            "ed_rev",
            "EditorPass#2026",
            "Desktop",
            "10.0.0.1",
            None,
            1_100,
            600_000,
        )
        .await
        .unwrap();
    assert!(
        guard
            .verify_human_session_access(&ses.raw_token, p1.id, Action::EditContent, 1_200)
            .await
            .is_ok()
    );

    let (jid, _) = queue
        .enqueue(
            EnqueueRequest {
                kind: "export_batch".to_owned(),
                priority: 5,
                idempotency_key: None,
                payload_json: format!("{{\"actor\":\"{}\"}}", editor.user_uid),
                run_after_ms: 1_200,
                max_attempts: 2,
            },
            1_200,
        )
        .await
        .unwrap();

    // Worker claims the job BEFORE revocation!
    let claimed = queue
        .claim_next("worker-1", 1_300, 10_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.job_id, jid);

    // 2. Admin revokes editor's project membership WHILE job is in-flight!
    guard
        .revoke_project_membership(
            p1.id,
            &editor.user_uid,
            &init.admin_user.user_uid,
            "left_project",
            1_400,
        )
        .await
        .unwrap();

    // Old session immediately loses access to the project!
    assert!(matches!(
        guard
            .verify_human_session_access(&ses.raw_token, p1.id, Action::EditContent, 1_500)
            .await,
        Err(RevocationError::Revoked(_))
    ));

    // Claimed job attempts to publish -> REJECTED with RevokedBeforeCommit, ZERO side effects, job canceled!
    let published = Arc::new(AtomicUsize::new(0));
    let pub_c = published.clone();
    let commit_res = guard
        .commit_claimed_job_with_recheck(
            &queue,
            &claimed,
            "req-job-1",
            editor.id,
            p1.id,
            Action::EditContent,
            1_600,
            move || {
                pub_c.fetch_add(1, Ordering::SeqCst);
                "should-not-publish"
            },
        )
        .await;
    assert_eq!(commit_res, Err(RevocationError::RevokedBeforeCommit));
    assert_eq!(published.load(Ordering::SeqCst), 0);
    assert_eq!(queue.get_job(&jid).await.unwrap().status, "canceled");

    // 3. Agent emergency revoke immediately blocks Agent token access
    let agents = AgentIdentityService::new(pool.clone(), hasher.clone(), sessions.clone());
    let ag = agents
        .create_agent(init.admin_user.id, "Bot", "Help", 2_000)
        .await
        .unwrap();
    agents
        .set_api_channels(ag.id, true, false, 2_050)
        .await
        .unwrap();
    authz
        .set_project_member(p1.id, &ag.agent_uid, "agent", ProjectRole::Agent, &[])
        .await
        .unwrap();
    let tok = creds
        .issue_agent_token(
            ag.id,
            TokenChannel::Rest,
            Some(&p1.project_uid),
            60_000,
            2_100,
        )
        .await
        .unwrap();
    assert!(
        guard
            .verify_agent_token_access(
                &tok.raw_token_once,
                TokenChannel::Rest,
                &p1.project_uid,
                2_200
            )
            .await
            .is_ok()
    );
    creds
        .emergency_revoke_agent(ag.id, &init.admin_user.user_uid, 2_300)
        .await
        .unwrap();
    assert!(matches!(
        guard
            .verify_agent_token_access(
                &tok.raw_token_once,
                TokenChannel::Rest,
                &p1.project_uid,
                2_400
            )
            .await,
        Err(RevocationError::Revoked(_))
    ));

    // 4. Disabling user also immediately invalidates session
    let gov = GovernanceService::new(pool.clone(), hasher, sessions, &dir);
    gov.disable_user(
        &init.admin_user.user_uid,
        editor.id,
        "dis-ed",
        "disabled",
        3_000,
    )
    .await
    .unwrap();
    assert!(matches!(
        guard
            .verify_human_session_access(&ses.raw_token, p1.id, Action::ViewProject, 3_100)
            .await,
        Err(RevocationError::Revoked("session_revoked_or_expired"))
    ));

    let _ = fs::remove_dir_all(&dir);
}
