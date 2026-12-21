use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::governance::{GovernanceError, GovernanceService};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::onboarding::OnboardingService;
use nookrel_adapters::session::{SessionError, SessionService};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t020-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_last_admin_protection_concurrent_removal_and_disable_revocation() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("gov1.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t020"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t020".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "admin1".to_owned(),
            admin_email: None,
            admin_password: "AdminOnePass#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher.clone());
    let admin2 = onb
        .admin_create_user(
            init.admin_user.id,
            "mk-a2",
            "admin2",
            None,
            "AdminTwoPass#2026",
            "root_admin",
            Some("en"),
        )
        .await
        .unwrap();
    let member = onb
        .admin_create_user(
            init.admin_user.id,
            "mk-m1",
            "member1",
            None,
            "MemberOnePass#2026",
            "member",
            Some("zh-CN"),
        )
        .await
        .unwrap();

    let gov = GovernanceService::new(pool.clone(), hasher, sessions.clone(), &dir);

    // 1. Concurrent demotion of BOTH root_admins -> at most 1 succeeds, >= 1 active root_admin remains!
    let (r1, r2) = tokio::join!(
        gov.demote_admin(&init.admin_user.user_uid, admin2.id, "dem-1", 1_000),
        gov.demote_admin(&admin2.user_uid, init.admin_user.id, "dem-2", 1_001)
    );
    assert_eq!(usize::from(r1.is_ok()) + usize::from(r2.is_ok()), 1);
    assert_eq!(
        usize::from(matches!(
            r1,
            Err(GovernanceError::LastAdminProtected | GovernanceError::Forbidden)
        )) + usize::from(matches!(
            r2,
            Err(GovernanceError::LastAdminProtected | GovernanceError::Forbidden)
        )),
        1
    );

    let surviving_admin_uid = if r1.is_ok() {
        &init.admin_user.user_uid
    } else {
        &admin2.user_uid
    };
    let surviving_admin_id = if r1.is_ok() {
        init.admin_user.id
    } else {
        admin2.id
    };
    // Surviving last admin still cannot demote themselves (LastAdminProtected)
    assert_eq!(
        gov.demote_admin(surviving_admin_uid, surviving_admin_id, "dem-last", 1_050)
            .await,
        Err(GovernanceError::LastAdminProtected)
    );
    // Non-admin member cannot demote or disable anyone (Forbidden)
    assert_eq!(
        gov.demote_admin(&member.user_uid, surviving_admin_id, "dem-nonadm", 1_060)
            .await,
        Err(GovernanceError::Forbidden)
    );
    assert_eq!(
        gov.disable_user(
            &member.user_uid,
            surviving_admin_id,
            "dis-nonadm",
            "nope",
            1_070
        )
        .await,
        Err(GovernanceError::Forbidden)
    );

    let remaining_admins: i64 = pool
        .read(|conn| {
            let c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM team_memberships tm JOIN users u ON u.id = tm.user_id
                 WHERE tm.role = 'root_admin' AND u.status = 'active'",
                [],
                |r| r.get(0),
            )?;
            Ok(c)
        })
        .await
        .unwrap();
    assert_eq!(remaining_admins, 1);

    // 2. Disable member1 -> active session immediately revoked, revocation_log & audit preserved (append-only)
    let m_ses = sessions
        .login_create_session(
            &auth,
            "l-m1",
            "member1",
            "MemberOnePass#2026",
            "Laptop",
            "10.0.0.5",
            None,
            2_000,
            600_000,
        )
        .await
        .unwrap();
    gov.disable_user(
        surviving_admin_uid,
        member.id,
        "dis-1",
        "offboarding",
        2_500,
    )
    .await
    .unwrap();
    assert_eq!(
        sessions.validate_session(&m_ses.raw_token, 2_600).await,
        Err(SessionError::InvalidSession)
    );

    // Verify revocation_log is append-only (DELETE rejected by trigger)
    let del_blocked = pool
        .write(|conn| Ok(conn.execute("DELETE FROM revocation_log", []).is_err()))
        .await
        .unwrap();
    assert!(del_blocked);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_local_owner_recovery_auth_generation_and_reopen_persistence() {
    let dir = temp_dir("c02");
    let db_path = dir.join("gov2.db");
    let pool = DbPool::open(&db_path, 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t020-2"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b2".to_owned(),
            init_token: "boot-t020-2".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "owner_root".to_owned(),
            admin_email: None,
            admin_password: "OldOwnerPass#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let gov = GovernanceService::new(pool.clone(), hasher.clone(), sessions.clone(), &dir);

    let old_ses = sessions
        .login_create_session(
            &auth,
            "l-own",
            "owner_root",
            "OldOwnerPass#2026",
            "Desktop",
            "10.0.0.9",
            None,
            1_000,
            600_000,
        )
        .await
        .unwrap();

    // 1. Missing host recovery permit -> rejected
    assert_eq!(
        gov.local_owner_recover(
            "rec-no-host",
            init.admin_user.id,
            &init.recovery_credential_once,
            "RecoveredPass#2026",
            2_000,
        )
        .await,
        Err(GovernanceError::HostControlRequired)
    );

    // 2. Host permit present but wrong recovery credential -> rejected
    fs::write(gov.host_recovery_permit_path(), "host-verified\n").unwrap();
    assert_eq!(
        gov.local_owner_recover(
            "rec-bad-cred",
            init.admin_user.id,
            "nkr-rec-wrong-credential",
            "RecoveredPass#2026",
            2_100,
        )
        .await,
        Err(GovernanceError::InvalidRecoveryCredential)
    );

    // 3. Valid host permit + valid recovery credential -> succeeds ONCE, bumps auth_generation, revokes old session
    let rec_res = gov
        .local_owner_recover(
            "rec-ok",
            init.admin_user.id,
            &init.recovery_credential_once,
            "RecoveredPass#2026",
            2_200,
        )
        .await
        .unwrap();
    assert_eq!(rec_res.new_auth_generation, 2);
    assert_eq!(rec_res.revoked_sessions, 1);
    assert_eq!(
        sessions.validate_session(&old_ses.raw_token, 2_300).await,
        Err(SessionError::InvalidSession)
    );

    // 4. Reusing old recovery credential fails (even if host permit is re-created)
    fs::write(gov.host_recovery_permit_path(), "host-verified\n").unwrap();
    assert_eq!(
        gov.local_owner_recover(
            "rec-replay",
            init.admin_user.id,
            &init.recovery_credential_once,
            "AnotherPass#2026",
            2_400,
        )
        .await,
        Err(GovernanceError::InvalidRecoveryCredential)
    );

    // 5. Simulate container recreate: close pool and reopen on same volume -> identity & auth_generation preserved!
    drop(gov);
    drop(sessions);
    drop(auth);
    drop(boot);
    drop(pool);

    let pool2 = DbPool::open(&db_path, 1, 16).unwrap();
    let sessions2 = SessionService::new(pool2.clone(), true);
    let gov2 = GovernanceService::new(pool2.clone(), hasher.clone(), sessions2, &dir);
    let auth2 = AuthService::new(
        pool2.clone(),
        hasher,
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();

    assert_eq!(gov2.current_auth_generation().await.unwrap(), 2);
    let p_after_recreate = auth2
        .authenticate(
            "l-after-recreate",
            "owner_root",
            "RecoveredPass#2026",
            "10.0.0.9",
            3_000,
        )
        .await
        .unwrap();
    assert_eq!(p_after_recreate.user_uid, init.admin_user.user_uid);

    let _ = fs::remove_dir_all(&dir);
}
