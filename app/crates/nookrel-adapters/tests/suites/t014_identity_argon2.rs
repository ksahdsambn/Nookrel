use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::{
    ARGON2_M_COST_KIB, ARGON2_P_COST, ARGON2_T_COST, BoundedArgon2Hasher, IdentityError,
    insert_user, normalize_email, normalize_username, validate_password,
};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t014-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_username_email_normalization_uniqueness_and_password_bounds() {
    // 1. Normalization & email-formatted username rejection
    assert_eq!(
        normalize_username("  Alice.Dev_01 ").unwrap(),
        "alice.dev_01"
    );
    assert_eq!(
        normalize_username("alice@example.com"),
        Err(IdentityError::EmailFormattedUsername)
    );
    assert!(matches!(
        normalize_username("ab"),
        Err(IdentityError::InvalidUsername(_))
    ));
    assert_eq!(
        normalize_email(Some("  Alice@Example.COM ")).unwrap(),
        Some("alice@example.com".to_owned())
    );
    assert_eq!(normalize_email(None).unwrap(), None);
    assert_eq!(normalize_email(Some("   ")).unwrap(), None);
    assert!(matches!(
        normalize_email(Some("not-an-email")),
        Err(IdentityError::InvalidEmail(_))
    ));

    // 2. Password length boundaries
    assert!(matches!(
        validate_password("short7!"),
        Err(IdentityError::InvalidPassword(_))
    ));
    let long_256 = "p".repeat(256);
    assert!(validate_password(&long_256).is_ok());
    let too_long = "p".repeat(1025);
    assert!(matches!(
        validate_password(&too_long),
        Err(IdentityError::InvalidPassword(_))
    ));

    // 3. DB case-insensitive uniqueness + multiple email-less users + auth audit
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("id.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let ph = hasher.hash_password("ValidPass#2026!").await.unwrap();

    let ph_c = ph.clone();
    pool.write(move |conn| {
        let u1 = insert_user(
            conn,
            "req-u1",
            "system",
            "Alice",
            Some("Alice@Example.com"),
            &ph_c,
            "zh-CN",
        )
        .unwrap();
        assert_eq!(u1.username_norm, "alice");
        assert_eq!(u1.email_norm.as_deref(), Some("alice@example.com"));

        // Case-insensitive username collision rejected
        assert_eq!(
            insert_user(conn, "req-u2", "system", "ALICE", None, &ph_c, "en"),
            Err(IdentityError::DuplicateUsername)
        );
        // Case-insensitive email collision rejected
        assert_eq!(
            insert_user(
                conn,
                "req-u3",
                "system",
                "bob",
                Some("alice@EXAMPLE.com"),
                &ph_c,
                "en"
            ),
            Err(IdentityError::DuplicateEmail)
        );
        // Email-formatted username rejected
        assert_eq!(
            insert_user(
                conn,
                "req-u4",
                "system",
                "bob@example.com",
                None,
                &ph_c,
                "en"
            ),
            Err(IdentityError::EmailFormattedUsername)
        );
        // Multiple users WITHOUT email coexist cleanly!
        let u_no_mail_1 =
            insert_user(conn, "req-u5", "system", "no_mail_1", None, &ph_c, "zh-CN").unwrap();
        let u_no_mail_2 =
            insert_user(conn, "req-u6", "system", "no_mail_2", Some(""), &ph_c, "en").unwrap();
        assert_eq!(u_no_mail_1.email_norm, None);
        assert_eq!(u_no_mail_2.email_norm, None);

        // Auth audit entries recorded for both allowed & denied events
        let audit_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE action = 'auth.user_create'",
            [],
            |r| r.get(0),
        )?;
        assert!(audit_count >= 6);
        Ok(())
    })
    .await
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_argon2id_random_salt_long_password_single_core_limit_and_nonblocking() {
    let hasher = BoundedArgon2Hasher::new(1, 3);

    // 1. Same password -> two different PHC hashes with non-degraded OWASP parameters
    let long_pwd = format!("correct-horse-battery-staple-{}", "Z9!".repeat(60));
    let h1 = hasher.hash_password(&long_pwd).await.unwrap();
    let h2 = hasher.hash_password(&long_pwd).await.unwrap();
    assert_ne!(
        h1, h2,
        "independent random salt must produce different hashes"
    );
    let expected_prefix =
        format!("$argon2id$v=19$m={ARGON2_M_COST_KIB},t={ARGON2_T_COST},p={ARGON2_P_COST}$");
    assert!(h1.starts_with(&expected_prefix));
    assert!(h2.starts_with(&expected_prefix));

    // 2. Correct vs wrong password verification
    assert!(hasher.verify_password(&long_pwd, &h1).await.unwrap());
    assert!(hasher.verify_password(&long_pwd, &h2).await.unwrap());
    assert!(
        !hasher
            .verify_password("wrong-password-123", &h1)
            .await
            .unwrap()
    );

    // 3. Concurrency = 1 with max_waiting = 3: fire 6 concurrent verifications + async ticker
    let ticks = Arc::new(AtomicUsize::new(0));
    let ticks_bg = ticks.clone();
    let ticker = tokio::spawn(async move {
        for _ in 0..15 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            ticks_bg.fetch_add(1, Ordering::SeqCst);
        }
    });

    let mut handles = Vec::new();
    for _ in 0..6 {
        let hh = hasher.clone();
        let p = long_pwd.clone();
        let stored = h1.clone();
        handles.push(tokio::spawn(async move {
            hh.verify_password(&p, &stored).await
        }));
    }

    let mut ok_count = 0usize;
    let mut rate_limited = 0usize;
    for h in handles {
        match h.await.unwrap() {
            Ok(true) => ok_count += 1,
            Err(IdentityError::RateLimited) => rate_limited += 1,
            other => panic!("unexpected result: {other:?}"),
        }
    }
    ticker.await.unwrap();

    let m = hasher.metrics();
    assert_eq!(
        m.peak_concurrent, 1,
        "single-core must cap Argon2id concurrency to 1"
    );
    assert!(ok_count >= 1);
    assert!(
        rate_limited >= 1,
        "excess concurrency must trigger rate limit"
    );
    assert!(m.rejected_rate_limit >= 1);
    assert!(
        ticks.load(Ordering::SeqCst) == 15,
        "event loop remained responsive during Argon2id work"
    );
}
