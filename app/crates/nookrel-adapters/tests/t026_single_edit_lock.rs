use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::{EditLockError, EditLockService};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t026-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_and_c02_three_way_contention_expiry_release_takeover_and_version_check() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("lock.db"), 1, 16).unwrap();
    let svc = EditLockService::new(pool.clone());

    let res_key = "synth_doc:doc-001";
    svc.seed_synthetic_resource(res_key, "Spec", "v1 body", "u-alice", 1_000)
        .await
        .unwrap();

    // 1. Two human members + one Agent contend concurrently for the same synthetic resource -> STRICTLY ONE wins!
    let (r_a, r_b, r_ag) = tokio::join!(
        svc.acquire_lease(res_key, "u-alice", "human", 10_000, 1_000),
        svc.acquire_lease(res_key, "u-bob", "human", 10_000, 1_000),
        svc.acquire_lease(res_key, "agt-1", "agent", 10_000, 1_000),
    );
    let results = [r_a, r_b, r_ag];
    let winners: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let blocked = results
        .iter()
        .filter(|r| matches!(r, Err(EditLockError::AlreadyLocked { .. })))
        .count();
    assert_eq!(
        winners.len(),
        1,
        "strictly one contender may hold the edit lease"
    );
    assert_eq!(blocked, 2);
    let first_lease = winners[0].clone();

    // Renew & commit valid version 1 -> version 2
    let renewed_exp = svc
        .renew_lease(res_key, &first_lease.lease_token, 10_000, 2_000)
        .await
        .unwrap();
    assert_eq!(renewed_exp, 12_000);
    let v2 = svc
        .commit_synthetic_write(
            res_key,
            &first_lease.lease_token,
            1,
            "v2 body",
            &first_lease.holder_uid,
            2_500,
        )
        .await
        .unwrap();
    assert_eq!(v2, 2);

    // Stale version check rejected even with valid lease
    assert_eq!(
        svc.commit_synthetic_write(
            res_key,
            &first_lease.lease_token,
            1,
            "stale overwrite",
            &first_lease.holder_uid,
            2_600,
        )
        .await,
        Err(EditLockError::VersionConflict {
            expected: 1,
            current: 2
        })
    );

    // 2. Release (close/logout) invalidates old lease immediately
    svc.release_lease(res_key, &first_lease.lease_token)
        .await
        .unwrap();
    assert_eq!(
        svc.commit_synthetic_write(
            res_key,
            &first_lease.lease_token,
            2,
            "after-release",
            &first_lease.holder_uid,
            2_700,
        )
        .await,
        Err(EditLockError::LeaseInvalidOrExpired)
    );

    // 3. Timeout expiry invalidates old lease and allows another holder to acquire
    let bob_lease = svc
        .acquire_lease(res_key, "u-bob", "human", 5_000, 3_000)
        .await
        .unwrap();
    assert_eq!(
        svc.commit_synthetic_write(
            res_key,
            &bob_lease.lease_token,
            2,
            "expired",
            "u-bob",
            8_000
        )
        .await,
        Err(EditLockError::LeaseInvalidOrExpired)
    );

    // Alice acquires after Bob's expiry
    let alice_lease = svc
        .acquire_lease(res_key, "u-alice", "human", 10_000, 8_100)
        .await
        .unwrap();

    // 4. Admin takeover: blank reason rejected!
    assert_eq!(
        svc.admin_takeover(res_key, "u-admin", "u-bob", "human", "   ", 10_000, 8_500)
            .await,
        Err(EditLockError::TakeoverReasonRequired)
    );

    // Valid takeover emits notification outbox event targeting displaced holder (u-alice) with exact reason
    let receipt = svc
        .admin_takeover(
            res_key,
            "u-admin",
            "u-bob",
            "human",
            "Alice went offline before deadline",
            10_000,
            8_600,
        )
        .await
        .unwrap();
    assert_eq!(receipt.previous_holder_uid.as_deref(), Some("u-alice"));
    let notif_uid = receipt
        .notification_event_uid
        .expect("notification outbox event");

    let payload_json: String = pool
        .read(move |conn| {
            let p: String = conn.query_row(
                "SELECT payload_json FROM outbox_events WHERE event_uid = ?1 AND topic = 'edit_lock.takeover'",
                [notif_uid],
                |r| r.get(0),
            )?;
            Ok(p)
        })
        .await
        .unwrap();
    assert!(payload_json.contains("\"displaced_holder\":\"u-alice\""));
    assert!(payload_json.contains("Alice went offline before deadline"));

    // Old holder (Alice) commit fails; new holder (Bob) commit succeeds!
    assert_eq!(
        svc.commit_synthetic_write(
            res_key,
            &alice_lease.lease_token,
            2,
            "displaced write",
            "u-alice",
            8_700,
        )
        .await,
        Err(EditLockError::LeaseInvalidOrExpired)
    );
    let v3 = svc
        .commit_synthetic_write(
            res_key,
            &receipt.new_lease.lease_token,
            2,
            "v3 by bob after takeover",
            "u-bob",
            8_800,
        )
        .await
        .unwrap();
    assert_eq!(v3, 3);

    let _ = fs::remove_dir_all(&dir);
}
