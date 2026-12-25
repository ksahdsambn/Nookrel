use nookrel_adapters::account_recovery::{
    AccountRecoveryService, RecoveryError, ResetRequestOutcome, SmtpConfig,
};
use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::onboarding::OnboardingService;
use nookrel_adapters::session::{SessionError, SessionService};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t019-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_mail_free_admin_reset_forced_change_reauth_and_unverified_email_block() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("rec1.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t019"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t019".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "root_adm".to_owned(),
            admin_email: None,
            admin_password: "RootPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher.clone());
    let alice = onb
        .admin_create_user(
            init.admin_user.id,
            "c-alice",
            "alice",
            Some("alice@nookrel.test"),
            "InitPass#2026",
            "member",
            Some("en"),
        )
        .await
        .unwrap();

    // Mail DISABLED (smtp = None)
    let rec = AccountRecoveryService::new(pool.clone(), hasher.clone(), sessions.clone(), None);

    // Alice logs in and gets an active session
    let ses1 = sessions
        .login_create_session(
            &auth,
            "l-a1",
            "alice",
            "InitPass#2026",
            "Laptop",
            "10.0.0.1",
            Some("en"),
            1_000,
            600_000,
        )
        .await
        .unwrap();

    // 1. Admin issues temp password with mail disabled -> old session invalidated, must_change_password = true
    let temp_pwd = rec
        .admin_issue_temp_password(init.admin_user.id, alice.id, "adm-rst-1", 2_000)
        .await
        .unwrap();
    assert_eq!(
        sessions.validate_session(&ses1.raw_token, 2_100).await,
        Err(SessionError::InvalidSession)
    );

    let p_temp = auth
        .authenticate("l-temp", "alice", &temp_pwd, "10.0.0.1", 2_500)
        .await
        .unwrap();
    assert!(p_temp.must_change_password);

    // 2. Forced password change clears must_change_password and revokes sessions
    rec.change_password(
        &auth,
        alice.id,
        "alice",
        "chg-1",
        &temp_pwd,
        "NewStrongPass#2026",
        "10.0.0.1",
        3_000,
    )
    .await
    .unwrap();
    let ses2 = sessions
        .login_create_session(
            &auth,
            "l-a2",
            "alice",
            "NewStrongPass#2026",
            "Laptop",
            "10.0.0.1",
            Some("en"),
            3_500,
            600_000,
        )
        .await
        .unwrap();
    assert!(!ses2.principal.must_change_password);

    // 3. Identifier change requires recent re-auth
    let active2 = sessions
        .validate_session(&ses2.raw_token, 500_000)
        .await
        .unwrap();
    assert_eq!(
        rec.change_identifier_with_reauth(
            &active2,
            "id-chg-fail",
            Some("alice_renamed"),
            None,
            500_000,
            300_000,
        )
        .await,
        Err(RecoveryError::Session(SessionError::ReauthRequired))
    );
    sessions
        .reauthenticate(
            &auth,
            &active2,
            "reauth-id",
            "NewStrongPass#2026",
            "10.0.0.1",
            500_000,
        )
        .await
        .unwrap();
    let refreshed2 = sessions
        .validate_session(&ses2.raw_token, 500_100)
        .await
        .unwrap();
    rec.change_identifier_with_reauth(
        &refreshed2,
        "id-chg-ok",
        Some("alice_renamed"),
        Some("alice2@nookrel.test"),
        500_100,
        300_000,
    )
    .await
    .unwrap();

    // 4. Unverified email CANNOT self-service recover!
    assert_eq!(
        rec.request_password_reset_by_email("alice2@nookrel.test", 600_000, 501_000)
            .await
            .unwrap(),
        ResetRequestOutcome::Suppressed
    );

    // 5. Verify email -> now self-service one-time reset works, invalidates old sessions, cannot reuse!
    let (vtok, mailed) = rec
        .request_email_verification(alice.id, 600_000, 502_000)
        .await
        .unwrap();
    assert!(!mailed);
    rec.confirm_email_verification(&vtok, 502_500)
        .await
        .unwrap();

    let ResetRequestOutcome::Issued {
        raw_token: rst_tok,
        mailed: rst_mailed,
        locale: rst_locale,
    } = rec
        .request_password_reset_by_email("alice2@nookrel.test", 600_000, 503_000)
        .await
        .unwrap()
    else {
        panic!("expected Issued after email verified");
    };
    assert!(!rst_mailed);
    assert_eq!(rst_locale, "en");

    rec.consume_password_reset(&rst_tok, "ResetFinalPass#2026", 504_000)
        .await
        .unwrap();
    // Old session revoked!
    assert_eq!(
        sessions.validate_session(&ses2.raw_token, 504_100).await,
        Err(SessionError::InvalidSession)
    );
    // Token cannot be reused!
    assert_eq!(
        rec.consume_password_reset(&rst_tok, "AnotherPass#2026", 504_200)
            .await,
        Err(RecoveryError::TokenAlreadyUsed)
    );

    let _ = fs::remove_dir_all(&dir);
}

async fn start_loopback_mock_smtp() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let cap_clone = captured.clone();

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let cap = cap_clone.clone();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"220 mock.local ESMTP\r\n").await;
                let mut in_data = false;
                let mut body = String::new();
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if in_data {
                                if line == ".\r\n" {
                                    in_data = false;
                                    cap.lock().await.push(body.clone());
                                    body.clear();
                                    let _ = w.write_all(b"250 OK\r\n").await;
                                } else {
                                    body.push_str(&line);
                                }
                            } else if line.starts_with("DATA") {
                                in_data = true;
                                let _ = w
                                    .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                                    .await;
                            } else if line.starts_with("QUIT") {
                                let _ = w.write_all(b"221 Bye\r\n").await;
                                break;
                            } else {
                                let _ = w.write_all(b"250 OK\r\n").await;
                            }
                        }
                    }
                }
            });
        }
    });
    (port, captured)
}

#[tokio::test]
async fn c02_bilingual_smtp_invite_and_reset_for_known_and_unknown_recipients() {
    let dir = temp_dir("c02");
    let pool = DbPool::open(&dir.join("rec2.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t019-2"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b2".to_owned(),
            init_token: "boot-t019-2".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "root_adm2".to_owned(),
            admin_email: None,
            admin_password: "RootPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let onb = OnboardingService::new(pool.clone(), hasher.clone());
    let u_zh = onb
        .admin_create_user(
            init.admin_user.id,
            "u-zh",
            "user_zh",
            Some("zh-user@nookrel.test"),
            "PassZh#2026",
            "member",
            Some("zh-CN"),
        )
        .await
        .unwrap();
    let u_en = onb
        .admin_create_user(
            init.admin_user.id,
            "u-en",
            "user_en",
            Some("en-user@nookrel.test"),
            "PassEn#2026",
            "member",
            Some("en"),
        )
        .await
        .unwrap();

    // Use live Mailpit when NK_TEST_SMTP_HOST & NK_TEST_SMTP_PORT are provided, else local loopback mock
    let live_host = std::env::var("NK_TEST_SMTP_HOST").ok();
    let live_port = std::env::var("NK_TEST_SMTP_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok());

    let (smtp_cfg, mock_capture) = if let (Some(h), Some(p)) = (live_host, live_port) {
        (
            #[allow(clippy::needless_update)]
            SmtpConfig {
                host: h,
                port: p,
                from_addr: "noreply@nookrel.test".to_owned(),
                base_url: "https://nookrel.test".to_owned(),
                ..Default::default()
            },
            None,
        )
    } else {
        let (port, cap) = start_loopback_mock_smtp().await;
        (
            #[allow(clippy::needless_update)]
            SmtpConfig {
                host: "127.0.0.1".to_owned(),
                port,
                from_addr: "noreply@nookrel.test".to_owned(),
                base_url: "https://nookrel.test".to_owned(),
                ..Default::default()
            },
            Some(cap),
        )
    };

    let rec = AccountRecoveryService::new(pool.clone(), hasher, sessions, Some(smtp_cfg));

    // Verify both known users' emails via SMTP
    let (v_zh, m1) = rec
        .request_email_verification(u_zh.id, 900_000, 1_000)
        .await
        .unwrap();
    assert!(m1);
    rec.confirm_email_verification(&v_zh, 1_500).await.unwrap();

    let (v_en, m2) = rec
        .request_email_verification(u_en.id, 900_000, 2_000)
        .await
        .unwrap();
    assert!(m2);
    rec.confirm_email_verification(&v_en, 2_500).await.unwrap();

    // Known users receive password reset emails in their OWN saved locale (zh-CN vs en)
    let r_zh = rec
        .request_password_reset_by_email("zh-user@nookrel.test", 1_800_000, 3_000)
        .await
        .unwrap();
    let r_en = rec
        .request_password_reset_by_email("en-user@nookrel.test", 1_800_000, 3_500)
        .await
        .unwrap();
    assert!(
        matches!(r_zh, ResetRequestOutcome::Issued { mailed: true, ref locale, .. } if locale == "zh-CN")
    );
    assert!(
        matches!(r_en, ResetRequestOutcome::Issued { mailed: true, ref locale, .. } if locale == "en")
    );

    // Unknown invited recipients receive bilingual invite emails with identical invite path & expiry
    let m_inv_zh = rec
        .send_invite_email(
            "guest-zh@nookrel.test",
            "/invite/tok-same-123",
            Some("zh-CN"),
            60,
        )
        .await
        .unwrap();
    let m_inv_en = rec
        .send_invite_email(
            "guest-en@nookrel.test",
            "/invite/tok-same-123",
            Some("en"),
            60,
        )
        .await
        .unwrap();
    assert_eq!(m_inv_zh.locale, "zh-CN");
    assert_eq!(m_inv_en.locale, "en");
    assert!(m_inv_zh.body.contains("/invite/tok-same-123") && m_inv_zh.body.contains("60"));
    assert!(m_inv_en.body.contains("/invite/tok-same-123") && m_inv_en.body.contains("60"));

    if let Some(cap) = mock_capture {
        let msgs = cap.lock().await;
        assert_eq!(msgs.len(), 6); // 2 verify + 2 reset + 2 invite
        assert!(
            msgs.iter()
                .any(|m| m.contains("X-Nookrel-Locale: zh-CN")
                    && m.contains("邀请加入 Nookrel 团队"))
        );
        assert!(
            msgs.iter().any(|m| m.contains("X-Nookrel-Locale: en")
                && m.contains("You are invited to join Nookrel"))
        );
        assert!(
            msgs.iter().any(|m| m.contains("X-Nookrel-Locale: zh-CN")
                && m.contains("重置您的 Nookrel 登录密码"))
        );
        assert!(msgs.iter().any(
            |m| m.contains("X-Nookrel-Locale: en") && m.contains("Reset your Nookrel password")
        ));
    }

    let _ = fs::remove_dir_all(&dir);
}
