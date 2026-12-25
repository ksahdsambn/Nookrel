use nookrel_adapters::auth::{AuthError, AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::{BoundedArgon2Hasher, insert_user};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t016-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_unified_identifier_no_email_and_non_enumerating_errors() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("auth.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let limiter = LoginRateLimiter::new(RateLimitConfig::default());
    let auth = AuthService::new(pool.clone(), hasher.clone(), limiter)
        .await
        .unwrap();

    let h_alice = hasher.hash_password("AlicePass#2026").await.unwrap();
    let h_nomail = hasher.hash_password("NoMailPass#2026").await.unwrap();
    let h_disabled = hasher.hash_password("DisabledPass#2026").await.unwrap();

    pool.write(move |conn| {
        insert_user(
            conn,
            "seed-1",
            "admin",
            "Alice",
            Some("Alice@Example.com"),
            &h_alice,
            "zh-CN",
        )
        .unwrap();
        insert_user(
            conn,
            "seed-2",
            "admin",
            "nomail_user",
            None,
            &h_nomail,
            "en",
        )
        .unwrap();
        let u_dis = insert_user(
            conn,
            "seed-3",
            "admin",
            "disabled_user",
            Some("dis@example.com"),
            &h_disabled,
            "zh-CN",
        )
        .unwrap();
        conn.execute(
            "UPDATE users SET status = 'disabled' WHERE id = ?1",
            [u_dis.id],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // 1. Both username and case-variant bound email resolve to the SAME principal
    let p_by_user = auth
        .authenticate("req-1", "  ALICE ", "AlicePass#2026", "10.0.0.1", 1_000)
        .await
        .unwrap();
    let p_by_email = auth
        .authenticate(
            "req-2",
            "alice@EXAMPLE.com",
            "AlicePass#2026",
            "10.0.0.1",
            2_000,
        )
        .await
        .unwrap();
    assert_eq!(p_by_user.user_uid, p_by_email.user_uid);
    assert_eq!(p_by_user.username_norm, "alice");

    // 2. Email-less account logs in cleanly with username
    let p_nomail = auth
        .authenticate("req-3", "nomail_user", "NoMailPass#2026", "10.0.0.2", 3_000)
        .await
        .unwrap();
    assert_eq!(p_nomail.email_norm, None);
    assert_eq!(p_nomail.locale, "en");

    // 3. Unknown user, wrong password, disabled user, and malformed input ALL produce identical InvalidCredentials
    let err_unknown = auth
        .authenticate("req-4", "nobody_here", "AnyPass#2026", "10.0.0.3", 4_000)
        .await
        .unwrap_err();
    let err_wrong_pwd = auth
        .authenticate("req-5", "alice", "WrongPass#9999", "10.0.0.4", 5_000)
        .await
        .unwrap_err();
    let err_disabled = auth
        .authenticate(
            "req-6",
            "disabled_user",
            "DisabledPass#2026",
            "10.0.0.5",
            6_000,
        )
        .await
        .unwrap_err();
    let err_malformed = auth
        .authenticate("req-7", "   ", "AnyPass#2026", "10.0.0.6", 7_000)
        .await
        .unwrap_err();

    assert_eq!(err_unknown, AuthError::InvalidCredentials);
    assert_eq!(err_wrong_pwd, AuthError::InvalidCredentials);
    assert_eq!(err_disabled, AuthError::InvalidCredentials);
    assert_eq!(err_malformed, AuthError::InvalidCredentials);
    assert_eq!(err_unknown.to_string(), err_wrong_pwd.to_string());
    assert_eq!(err_disabled.to_string(), err_wrong_pwd.to_string());

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_account_and_ip_rate_limiting_with_recovery() {
    let dir = temp_dir("c02");
    let pool = DbPool::open(&dir.join("rl.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let limiter = LoginRateLimiter::new(RateLimitConfig {
        max_account_failures: 2,
        max_ip_failures: 3,
        window_ms: 60_000,
        lockout_ms: 30_000,
    });
    let auth = AuthService::new(pool.clone(), hasher.clone(), limiter)
        .await
        .unwrap();

    let h_bob = hasher.hash_password("BobSecret#2026").await.unwrap();
    pool.write(move |conn| {
        insert_user(
            conn,
            "seed-bob",
            "admin",
            "bob",
            Some("bob@example.com"),
            &h_bob,
            "zh-CN",
        )
        .unwrap();
        Ok(())
    })
    .await
    .unwrap();

    // 1. Account rate limit: 2 failures across different IPs lock `bob`
    assert_eq!(
        auth.authenticate("rl-1", "bob", "wrong-1", "10.1.0.1", 10_000)
            .await
            .unwrap_err(),
        AuthError::InvalidCredentials
    );
    assert_eq!(
        auth.authenticate("rl-2", "bob", "wrong-2", "10.1.0.2", 11_000)
            .await
            .unwrap_err(),
        AuthError::InvalidCredentials
    );
    assert!(matches!(
        auth.authenticate("rl-3", "bob", "BobSecret#2026", "10.1.0.3", 12_000)
            .await,
        Err(AuthError::RateLimited { .. })
    ));

    // Advance clock past lockout (11_000 + 30_000 = 41_000) -> recovers and valid login succeeds!
    let recovered = auth
        .authenticate("rl-4", "bob", "BobSecret#2026", "10.1.0.3", 42_000)
        .await
        .unwrap();
    assert_eq!(recovered.username_norm, "bob");

    // 2. Source-IP rate limit: 3 failures across 3 DIFFERENT accounts from same IP locks that IP
    for (idx, acct) in ["ghost1", "ghost2", "ghost3"].iter().enumerate() {
        assert_eq!(
            auth.authenticate(
                &format!("ip-{idx}"),
                acct,
                "bad-pass",
                "192.0.2.99",
                50_000 + (idx as i64) * 100
            )
            .await
            .unwrap_err(),
            AuthError::InvalidCredentials
        );
    }
    assert!(matches!(
        auth.authenticate("ip-blocked", "bob", "BobSecret#2026", "192.0.2.99", 51_000)
            .await,
        Err(AuthError::RateLimited { .. })
    ));

    // Advance clock past IP lockout (50_200 + 30_000 = 80_200) -> IP recovers!
    let ip_ok = auth
        .authenticate(
            "ip-recovered",
            "bob",
            "BobSecret#2026",
            "192.0.2.99",
            85_000,
        )
        .await
        .unwrap();
    assert_eq!(ip_ok.username_norm, "bob");

    let _ = fs::remove_dir_all(&dir);
}
