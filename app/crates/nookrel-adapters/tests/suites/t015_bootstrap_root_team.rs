use nookrel_adapters::bootstrap::{BootstrapError, BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_domain::sha256_b64url;
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t015-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_token_guard_concurrent_init_once_and_closed_afterward() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("boot.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();

    // 1. Without configured init token -> rejected
    let svc_no_tok = BootstrapService::new(pool.clone(), hasher.clone(), None);
    let err_no_tok = svc_no_tok
        .initialize(InitRequest {
            request_id: "req-no-tok".to_owned(),
            init_token: "anything".to_owned(),
            team_name: "Acme".to_owned(),
            admin_username: "owner1".to_owned(),
            admin_email: Some("owner1@example.com".to_owned()),
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await;
    assert_eq!(err_no_tok, Err(BootstrapError::InitTokenNotConfigured));
    assert!(!svc_no_tok.is_initialized().await.unwrap());

    // 2. Wrong init token -> rejected
    let svc = BootstrapService::new(
        pool.clone(),
        hasher.clone(),
        Some("owner-secret-token-2026"),
    );
    let err_bad_tok = svc
        .initialize(InitRequest {
            request_id: "req-bad-tok".to_owned(),
            init_token: "wrong-token".to_owned(),
            team_name: "Acme".to_owned(),
            admin_username: "owner1".to_owned(),
            admin_email: None,
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await;
    assert_eq!(err_bad_tok, Err(BootstrapError::InvalidInitToken));
    assert!(!svc.is_initialized().await.unwrap());

    // 3. Two concurrent valid initialization requests -> EXACTLY ONE succeeds!
    let r1 = InitRequest {
        request_id: "req-conc-1".to_owned(),
        init_token: "owner-secret-token-2026".to_owned(),
        team_name: "Nookrel Root".to_owned(),
        admin_username: "admin_one".to_owned(),
        admin_email: Some("admin1@example.com".to_owned()),
        admin_password: "StrongPassword#1".to_owned(),
        visitor_locale: Some("zh-CN".to_owned()),
    };
    let r2 = InitRequest {
        request_id: "req-conc-2".to_owned(),
        init_token: "owner-secret-token-2026".to_owned(),
        team_name: "Nookrel Root".to_owned(),
        admin_username: "admin_two".to_owned(),
        admin_email: Some("admin2@example.com".to_owned()),
        admin_password: "StrongPassword#2".to_owned(),
        visitor_locale: Some("en".to_owned()),
    };
    let (res1, res2) = tokio::join!(svc.initialize(r1), svc.initialize(r2));
    let ok_count = usize::from(res1.is_ok()) + usize::from(res2.is_ok());
    let already_count = usize::from(matches!(res1, Err(BootstrapError::AlreadyInitialized)))
        + usize::from(matches!(res2, Err(BootstrapError::AlreadyInitialized)));
    assert_eq!(ok_count, 1, "exactly one concurrent init must succeed");
    assert_eq!(
        already_count, 1,
        "the second concurrent init must be rejected"
    );
    assert!(svc.is_initialized().await.unwrap());

    // 4. Reusing the same init token or re-calling endpoint fails
    let replay = svc
        .initialize(InitRequest {
            request_id: "req-replay".to_owned(),
            init_token: "owner-secret-token-2026".to_owned(),
            team_name: "Again".to_owned(),
            admin_username: "admin_three".to_owned(),
            admin_email: None,
            admin_password: "StrongPassword#3".to_owned(),
            visitor_locale: None,
        })
        .await;
    assert_eq!(replay, Err(BootstrapError::AlreadyInitialized));

    // 5. DB has strictly 1 root_team and 1 root_admin membership
    let (team_count, admin_count): (i64, i64) = pool
        .read(|conn| {
            let tc: i64 = conn.query_row("SELECT COUNT(*) FROM root_team", [], |r| r.get(0))?;
            let ac: i64 = conn.query_row(
                "SELECT COUNT(*) FROM team_memberships WHERE role = 'root_admin'",
                [],
                |r| r.get(0),
            )?;
            Ok((tc, ac))
        })
        .await
        .unwrap();
    assert_eq!(team_count, 1);
    assert_eq!(admin_count, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_recovery_credential_hash_only_and_bilingual_admin_locale_persistence() {
    for (label, visitor_lang, expected_lang) in [
        ("en-init", Some("en"), "en"),
        ("zh-init", Some("zh-CN"), "zh-CN"),
        ("fallback-init", Some("fr-FR"), "zh-CN"),
    ] {
        let dir = temp_dir(label);
        let pool = DbPool::open(&dir.join("boot.db"), 1, 16).unwrap();
        let hasher = BoundedArgon2Hasher::single_core_default();
        let svc = BootstrapService::new(pool.clone(), hasher, Some("tok-locale-2026"));

        let res = svc
            .initialize(InitRequest {
                request_id: format!("req-{label}"),
                init_token: "tok-locale-2026".to_owned(),
                team_name: "Bilingual Team".to_owned(),
                admin_username: "first_admin".to_owned(),
                admin_email: None,
                admin_password: "LocalePassword#2026".to_owned(),
                visitor_locale: visitor_lang.map(str::to_owned),
            })
            .await
            .unwrap();

        assert_eq!(res.saved_locale, expected_lang);
        assert_eq!(res.admin_user.locale, expected_lang);
        assert!(res.recovery_credential_once.starts_with("nkr-rec-"));

        let expected_rec_hash = sha256_b64url(res.recovery_credential_once.as_bytes());
        let (stored_rec_hash, stored_locale): (String, String) = pool
            .read(|conn| {
                let rh: String = conn.query_row(
                    "SELECT recovery_code_hash FROM root_team WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                let loc: String = conn.query_row(
                    "SELECT locale FROM users WHERE username_norm = 'first_admin'",
                    [],
                    |r| r.get(0),
                )?;
                Ok((rh, loc))
            })
            .await
            .unwrap();

        assert_eq!(stored_rec_hash, expected_rec_hash);
        assert_ne!(stored_rec_hash, res.recovery_credential_once);
        assert_eq!(stored_locale, expected_lang);

        let _ = fs::remove_dir_all(&dir);
    }
}
