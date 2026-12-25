use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::onboarding::{OnboardingError, OnboardingService};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t018-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_public_registration_disabled_and_mail_free_admin_user_creation() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("onb1.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t018"));
    let init = boot
        .initialize(InitRequest {
            request_id: "boot-1".to_owned(),
            init_token: "boot-t018".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "root_owner".to_owned(),
            admin_email: None,
            admin_password: "RootPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher);

    // 1. Public registration is disabled by default
    assert!(!onb.public_registration_enabled());
    assert_eq!(
        onb.public_register("pub-1").await,
        Err(OnboardingError::PublicRegistrationDisabled)
    );

    // 2. Admin creates users WITHOUT mail service (one with email, one without email)
    let m1 = onb
        .admin_create_user(
            init.admin_user.id,
            "adm-c1",
            "member_one",
            Some("m1@example.com"),
            "MemberPass#1",
            "member",
            Some("zh-CN"),
        )
        .await
        .unwrap();
    let m2 = onb
        .admin_create_user(
            init.admin_user.id,
            "adm-c2",
            "member_nomail",
            None,
            "MemberPass#2",
            "member",
            Some("en"),
        )
        .await
        .unwrap();
    assert_eq!(m2.email_norm, None);

    // 3. Non-admin member cannot create users
    assert_eq!(
        onb.admin_create_user(
            m1.id,
            "nonadm-1",
            "intruder",
            None,
            "IntruderPass#1",
            "member",
            None,
        )
        .await,
        Err(OnboardingError::Forbidden)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_target_bound_invite_accept_reuse_mismatch_expire_and_revoke() {
    let dir = temp_dir("c02");
    let pool = DbPool::open(&dir.join("onb2.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t018-2"));
    let init = boot
        .initialize(InitRequest {
            request_id: "boot-2".to_owned(),
            init_token: "boot-t018-2".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "root_owner".to_owned(),
            admin_email: None,
            admin_password: "RootPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher);

    // Must bind at least username or email
    assert_eq!(
        onb.create_invite(init.admin_user.id, "inv-bad", None, None, 60_000, 1_000)
            .await,
        Err(OnboardingError::InviteTargetRequired)
    );

    // 1. Create target-bound invite (no mail service needed; only token hash in DB)
    let inv1 = onb
        .create_invite(
            init.admin_user.id,
            "inv-1",
            Some("carol"),
            Some("carol@example.com"),
            60_000,
            1_000,
        )
        .await
        .unwrap();
    let raw_tok_check = inv1.raw_token_once.clone();
    let raw_in_db: i64 = pool
        .read(move |conn| {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM team_invitations WHERE token_hash = ?1",
                [raw_tok_check],
                |r| r.get(0),
            )?;
            Ok(n)
        })
        .await
        .unwrap();
    assert_eq!(raw_in_db, 0, "invite token must not be stored in plaintext");

    // 2. Identity mismatch (wrong username or wrong email) rejected & invite stays valid
    assert_eq!(
        onb.accept_invite(
            "acc-bad-u",
            &inv1.raw_token_once,
            "mallory",
            Some("carol@example.com"),
            "CarolPass#2026",
            Some("en"),
            2_000,
        )
        .await,
        Err(OnboardingError::IdentityMismatch)
    );
    assert_eq!(
        onb.accept_invite(
            "acc-bad-e",
            &inv1.raw_token_once,
            "carol",
            Some("other@example.com"),
            "CarolPass#2026",
            Some("en"),
            2_100,
        )
        .await,
        Err(OnboardingError::IdentityMismatch)
    );

    // 3. Valid accept succeeds and grants team member role ONLY
    let accepted = onb
        .accept_invite(
            "acc-ok",
            &inv1.raw_token_once,
            "Carol",
            Some("CAROL@example.com"),
            "CarolPass#2026",
            Some("en"),
            2_500,
        )
        .await
        .unwrap();
    assert_eq!(accepted.user.username_norm, "carol");
    assert_eq!(accepted.team_role, "member");
    assert!(!accepted.can_create_project);

    // 4. Reusing the same invite link fails with InviteAlreadyUsed
    assert_eq!(
        onb.accept_invite(
            "acc-reuse",
            &inv1.raw_token_once,
            "carol",
            Some("carol@example.com"),
            "CarolPass#2026",
            Some("en"),
            3_000,
        )
        .await,
        Err(OnboardingError::InviteAlreadyUsed)
    );

    // 5. Expired invite link fails with InviteExpired
    let inv_exp = onb
        .create_invite(
            init.admin_user.id,
            "inv-exp",
            Some("dave"),
            None,
            5_000,
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(
        onb.accept_invite(
            "acc-exp",
            &inv_exp.raw_token_once,
            "dave",
            None,
            "DavePass#2026",
            Some("zh-CN"),
            15_000,
        )
        .await,
        Err(OnboardingError::InviteExpired)
    );

    // 6. Revoked invite link fails with InviteRevoked
    let inv_rev = onb
        .create_invite(
            init.admin_user.id,
            "inv-rev",
            Some("erin"),
            None,
            60_000,
            20_000,
        )
        .await
        .unwrap();
    onb.revoke_invite(init.admin_user.id, "rev-1", &inv_rev.invite_uid, 21_000)
        .await
        .unwrap();
    assert_eq!(
        onb.accept_invite(
            "acc-rev",
            &inv_rev.raw_token_once,
            "erin",
            None,
            "ErinPass#2026",
            Some("zh-CN"),
            22_000,
        )
        .await,
        Err(OnboardingError::InviteRevoked)
    );

    let _ = fs::remove_dir_all(&dir);
}
