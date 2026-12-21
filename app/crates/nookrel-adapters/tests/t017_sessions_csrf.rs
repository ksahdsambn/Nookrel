use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::{BoundedArgon2Hasher, insert_user};
use nookrel_adapters::session::{
    SessionError, SessionService, build_clear_session_cookie, require_recent_reauth,
    verify_write_origin_and_csrf,
};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t017-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_dual_client_login_secure_cookie_single_and_all_logout_and_expiry() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("ses1.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let ph = hasher.hash_password("SessionPass#2026").await.unwrap();
    pool.write(move |conn| {
        insert_user(
            conn,
            "seed-s1",
            "admin",
            "alice",
            Some("alice@example.com"),
            &ph,
            "zh-CN",
        )
        .unwrap();
        Ok(())
    })
    .await
    .unwrap();

    // Two independent clients log in
    let c1 = sessions
        .login_create_session(
            &auth,
            "l1",
            "alice",
            "SessionPass#2026",
            "Desktop-Firefox",
            "10.0.0.10",
            Some("zh-CN"),
            1_000,
            60_000,
        )
        .await
        .unwrap();
    let c2 = sessions
        .login_create_session(
            &auth,
            "l2",
            "alice@example.com",
            "SessionPass#2026",
            "Mobile-Safari",
            "10.0.0.20",
            Some("zh-CN"),
            2_000,
            60_000,
        )
        .await
        .unwrap();

    // Secure Cookie attributes verified
    assert!(c1.set_cookie_header.starts_with("__Host-nookrel_session="));
    assert!(c1.set_cookie_header.contains("HttpOnly"));
    assert!(c1.set_cookie_header.contains("SameSite=Lax"));
    assert!(c1.set_cookie_header.contains("Secure"));
    assert!(build_clear_session_cookie(true).contains("Max-Age=0"));

    // Plaintext token MUST NOT be stored in DB
    let raw_tok_check = c1.raw_token.clone();
    let raw_found: i64 = pool
        .read(move |conn| {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM sessions WHERE token_hash = ?1",
                [raw_tok_check],
                |r| r.get(0),
            )?;
            Ok(n)
        })
        .await
        .unwrap();
    assert_eq!(raw_found, 0);

    // Device list shows both sessions
    assert_eq!(
        sessions
            .list_active_devices(c1.principal.user_id, 3_000)
            .await
            .unwrap()
            .len(),
        2
    );

    // 1. Single-device logout: client 1 revoked, client 2 stays active!
    sessions.logout_single(&c1.raw_token, 4_000).await.unwrap();
    assert_eq!(
        sessions.validate_session(&c1.raw_token, 4_100).await,
        Err(SessionError::InvalidSession)
    );
    assert!(
        sessions
            .validate_session(&c2.raw_token, 4_100)
            .await
            .is_ok()
    );

    // 2. Logout all devices: client 2 also revoked!
    assert_eq!(
        sessions
            .logout_all_devices(c1.principal.user_id, 5_000)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sessions.validate_session(&c2.raw_token, 5_100).await,
        Err(SessionError::InvalidSession)
    );

    // 3. Expired session rejected
    let c3 = sessions
        .login_create_session(
            &auth,
            "l3",
            "alice",
            "SessionPass#2026",
            "Tablet",
            "10.0.0.30",
            None,
            10_000,
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(
        sessions.validate_session(&c3.raw_token, 15_000).await,
        Err(SessionError::ExpiredSession)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_csrf_origin_rotation_reauth_and_bilingual_locale_isolation() {
    let dir = temp_dir("c02");
    let pool = DbPool::open(&dir.join("ses2.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let ph1 = hasher.hash_password("UserOnePass#2026").await.unwrap();
    let ph2 = hasher.hash_password("UserTwoPass#2026").await.unwrap();
    pool.write(move |conn| {
        // User 1 already has saved preference "en"
        insert_user(conn, "s-u1", "admin", "u_en", None, &ph1, "en").unwrap();
        // User 2 has unset preference "" -> should inherit visitor's "zh-CN" on first login
        insert_user(conn, "s-u2", "admin", "u_new", None, &ph2, "").unwrap();
        Ok(())
    })
    .await
    .unwrap();

    // 1. User 1 logs in from a zh-CN visitor browser -> existing preference "en" takes priority!
    let s1 = sessions
        .login_create_session(
            &auth,
            "u1-login",
            "u_en",
            "UserOnePass#2026",
            "Browser-1",
            "10.0.1.1",
            Some("zh-CN"),
            1_000,
            600_000,
        )
        .await
        .unwrap();
    assert_eq!(s1.effective_locale, "en");

    let active1 = sessions
        .validate_session(&s1.raw_token, 2_000)
        .await
        .unwrap();

    // 2. Cross-site Origin & CSRF checks
    assert_eq!(
        verify_write_origin_and_csrf(
            &active1,
            "https://nookrel.example",
            Some("https://evil.example"),
            Some(&active1.csrf_token),
        ),
        Err(SessionError::CrossSiteOriginRejected)
    );
    assert_eq!(
        verify_write_origin_and_csrf(
            &active1,
            "https://nookrel.example",
            Some("https://nookrel.example"),
            Some("wrong-csrf"),
        ),
        Err(SessionError::InvalidCsrfToken)
    );
    assert!(
        verify_write_origin_and_csrf(
            &active1,
            "https://nookrel.example",
            Some("https://nookrel.example"),
            Some(&active1.csrf_token),
        )
        .is_ok()
    );

    // 3. Session rotation on privilege change invalidates old token immediately
    let (_new_uid, new_tok, _new_csrf) = sessions
        .rotate_session(&s1.raw_token, 3_000, 600_000)
        .await
        .unwrap();
    assert_eq!(
        sessions.validate_session(&s1.raw_token, 3_100).await,
        Err(SessionError::InvalidSession)
    );
    let rotated = sessions.validate_session(&new_tok, 3_100).await.unwrap();

    // 4. Sensitive operation requires recent re-auth (stale rejected, re-authed allowed)
    assert_eq!(
        require_recent_reauth(&rotated, 400_000, 300_000),
        Err(SessionError::ReauthRequired)
    );
    sessions
        .reauthenticate(
            &auth,
            &rotated,
            "reauth-1",
            "UserOnePass#2026",
            "10.0.1.1",
            400_000,
        )
        .await
        .unwrap();
    let refreshed = sessions.validate_session(&new_tok, 400_100).await.unwrap();
    assert!(require_recent_reauth(&refreshed, 400_100, 300_000).is_ok());

    // 5. Logout u_en and login u_new with visitor locale zh-CN -> no cross-account locale leak!
    sessions.logout_single(&new_tok, 401_000).await.unwrap();
    let s2 = sessions
        .login_create_session(
            &auth,
            "u2-login",
            "u_new",
            "UserTwoPass#2026",
            "Browser-1",
            "10.0.1.1",
            Some("zh-CN"),
            402_000,
            600_000,
        )
        .await
        .unwrap();
    assert_eq!(s2.effective_locale, "zh-CN");

    let _ = fs::remove_dir_all(&dir);
}
