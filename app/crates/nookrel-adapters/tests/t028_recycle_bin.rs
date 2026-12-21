use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::recycle_bin::{DEFAULT_RETENTION_MS, RecycleBinService, RecycleError};
use nookrel_adapters::session::SessionService;
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t028-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_and_c02_recycle_bin_30d_window_conflict_secondary_purge_and_audit_preservation() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("bin.db"), 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .unwrap();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher, Some("boot-t028"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t028".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "owner_t028".to_owned(),
            admin_email: None,
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let ses_issued = sessions
        .login_create_session(
            &auth,
            "l-own",
            "owner_t028",
            "OwnerPassword#2026",
            "Desktop",
            "10.0.0.1",
            None,
            1_000,
            3_600_000,
        )
        .await
        .unwrap();

    let ed = EditLockService::new(pool.clone());
    let bin = RecycleBinService::new(pool.clone());

    ed.seed_synthetic_resource(
        "doc:1",
        "Roadmap",
        "body-1",
        &init.admin_user.user_uid,
        1_000,
    )
    .await
    .unwrap();
    ed.seed_synthetic_resource(
        "doc:2",
        "Budget",
        "body-2",
        &init.admin_user.user_uid,
        1_000,
    )
    .await
    .unwrap();
    ed.seed_synthetic_resource(
        "doc:3",
        "OldNotes",
        "body-3",
        &init.admin_user.user_uid,
        1_000,
    )
    .await
    .unwrap();

    // 1. Register reference impact and verify preview before delete
    bin.register_reference("task:42", "doc:1", "linked_doc")
        .await
        .unwrap();
    let impacts = bin.check_reference_impact("doc:1").await.unwrap();
    assert_eq!(impacts.len(), 1);
    assert_eq!(impacts[0].source_key, "task:42");

    // 2. Soft-delete doc:1 -> default 30-day window verified!
    let t1 = bin
        .soft_delete(
            "doc:1",
            "/projects/p1/docs",
            &init.admin_user.user_uid,
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(t1.expires_at_ms, 10_000 + DEFAULT_RETENTION_MS);

    // Create an active resource with the SAME title "Roadmap" -> restore detects NameConflict!
    ed.seed_synthetic_resource(
        "doc:1-new",
        "Roadmap",
        "new body",
        &init.admin_user.user_uid,
        11_000,
    )
    .await
    .unwrap();
    assert_eq!(
        bin.restore(&t1.trash_uid, &init.admin_user.user_uid, None, 12_000)
            .await,
        Err(RecycleError::NameConflict("Roadmap".to_owned()))
    );
    // Restore with explicit rename succeeds to original location!
    let (loc, new_title) = bin
        .restore(
            &t1.trash_uid,
            &init.admin_user.user_uid,
            Some("Roadmap (Restored)"),
            12_500,
        )
        .await
        .unwrap();
    assert_eq!(loc, "/projects/p1/docs");
    assert_eq!(new_title, "Roadmap (Restored)");

    // 3. Permanent purge requires BOTH recent re-auth AND exact confirmation text
    let t2 = bin
        .soft_delete(
            "doc:2",
            "/projects/p1/docs",
            &init.admin_user.user_uid,
            20_000,
        )
        .await
        .unwrap();
    let stale_ses = sessions
        .validate_session(&ses_issued.raw_token, 500_000)
        .await
        .unwrap();
    // Stale re-auth rejected
    assert_eq!(
        bin.permanent_purge(&t2.trash_uid, &stale_ses, &t2.trash_uid, 500_000, 300_000)
            .await,
        Err(RecycleError::PurgeVerificationRequired)
    );
    // Re-authenticate, but wrong confirmation text still rejected
    sessions
        .reauthenticate(
            &auth,
            &stale_ses,
            "reauth-purge",
            "OwnerPassword#2026",
            "10.0.0.1",
            500_000,
        )
        .await
        .unwrap();
    let fresh_ses = sessions
        .validate_session(&ses_issued.raw_token, 500_100)
        .await
        .unwrap();
    assert_eq!(
        bin.permanent_purge(&t2.trash_uid, &fresh_ses, "wrong-confirm", 500_100, 300_000)
            .await,
        Err(RecycleError::PurgeVerificationRequired)
    );
    // Recent re-auth + exact confirmation succeeds!
    bin.permanent_purge(&t2.trash_uid, &fresh_ses, &t2.trash_uid, 500_200, 300_000)
        .await
        .unwrap();

    // 4. Controllable-clock 30-day expiry cleanup
    let t3 = bin
        .soft_delete(
            "doc:3",
            "/projects/p1/docs",
            &init.admin_user.user_uid,
            1_000_000,
        )
        .await
        .unwrap();
    // At day 29: not expired yet!
    assert_eq!(
        bin.cleanup_expired(1_000_000 + DEFAULT_RETENTION_MS - 1_000)
            .await
            .unwrap(),
        0
    );
    // At day 30+: expired and cleaned up!
    assert_eq!(
        bin.cleanup_expired(1_000_000 + DEFAULT_RETENTION_MS)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        bin.restore(
            &t3.trash_uid,
            &init.admin_user.user_uid,
            None,
            1_000_000 + DEFAULT_RETENTION_MS + 100
        )
        .await,
        Err(RecycleError::TrashNotFound(t3.trash_uid))
    );

    // 5. Audit records remain intact after permanent purge & expiry cleanup!
    let audit_count: i64 = pool
        .read(|conn| {
            let c: i64 = conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action LIKE 'recycle_bin.%'",
                [],
                |r| r.get(0),
            )?;
            Ok(c)
        })
        .await
        .unwrap();
    assert!(audit_count >= 6);

    let _ = fs::remove_dir_all(&dir);
}
