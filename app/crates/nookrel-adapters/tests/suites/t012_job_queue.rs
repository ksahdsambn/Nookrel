use nookrel_adapters::db::DbPool;
use nookrel_adapters::observability::write_kv_transactional;
use nookrel_adapters::queue::{EnqueueRequest, JobQueue, QueueError};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t012-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn now_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[tokio::test]
async fn c01_idle_zero_polling_and_early_insertion_wakeup() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("q.db"), 1, 32).unwrap();
    let queue = JobQueue::new(pool);

    // 1. Empty queue: start event-driven waiter and observe 300ms -> 0 extra DB polls!
    queue.reset_db_poll_count();
    let q_wait = queue.clone();
    let handle = tokio::spawn(async move { q_wait.wait_until_ready(now_ms).await });

    tokio::time::sleep(Duration::from_millis(300)).await;
    // Exactly 1 initial check before sleeping on Notify, 0 periodic polls during 300ms idle!
    assert_eq!(queue.db_poll_count(), 1);
    assert!(!handle.is_finished());

    // 2. Insert a far-future low-priority job (10s later) -> wakes waiter once to re-arm deadline
    let base = now_ms();
    let (far_id, inserted) = queue
        .enqueue(
            EnqueueRequest {
                kind: "slow".to_owned(),
                priority: 1,
                idempotency_key: Some("k-far".to_owned()),
                payload_json: "{}".to_owned(),
                run_after_ms: base + 10_000,
                max_attempts: 3,
            },
            base,
        )
        .await
        .unwrap();
    assert!(inserted);
    handle.await.unwrap().unwrap();

    // 3. Re-enter wait on the 10s deadline, then insert an immediate high-priority job -> wakes immediately!
    let q_wait2 = queue.clone();
    let t0 = Instant::now();
    let handle2 = tokio::spawn(async move { q_wait2.wait_until_ready(now_ms).await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!handle2.is_finished());

    let (urgent_id, _) = queue
        .enqueue(
            EnqueueRequest {
                kind: "urgent".to_owned(),
                priority: 10,
                idempotency_key: Some("k-urgent".to_owned()),
                payload_json: "{}".to_owned(),
                run_after_ms: base,
                max_attempts: 3,
            },
            base,
        )
        .await
        .unwrap();

    handle2.await.unwrap().unwrap();
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "early insertion must wake immediately, took {:?}",
        elapsed
    );

    // 4. Priority ordering: claim_next picks urgent_id (priority 10) first
    let claimed = queue
        .claim_next("worker-a", now_ms(), 5_000)
        .await
        .unwrap()
        .expect("urgent job claimable");
    assert_eq!(claimed.job_id, urgent_id);
    assert_ne!(claimed.job_id, far_id);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c02_lease_checkpoint_waiting_cancel_backoff_dead_letter_and_restart() {
    let dir = temp_dir("c02");
    let pool = DbPool::open(&dir.join("q2.db"), 1, 32).unwrap();
    let queue = JobQueue::new(pool);

    // 1. Idempotency: duplicate key returns same job_id without creating a second job
    let (jid1, new1) = queue
        .enqueue(
            EnqueueRequest {
                kind: "import".to_owned(),
                priority: 5,
                idempotency_key: Some("idem-1".to_owned()),
                payload_json: "{\"rows\":100}".to_owned(),
                run_after_ms: 1_000,
                max_attempts: 4,
            },
            1_000,
        )
        .await
        .unwrap();
    let (jid1_dup, new2) = queue
        .enqueue(
            EnqueueRequest {
                kind: "import".to_owned(),
                priority: 5,
                idempotency_key: Some("idem-1".to_owned()),
                payload_json: "{\"rows\":100}".to_owned(),
                run_after_ms: 1_000,
                max_attempts: 4,
            },
            1_001,
        )
        .await
        .unwrap();
    assert!(new1);
    assert!(!new2);
    assert_eq!(jid1, jid1_dup);

    // 2. Claim, renew, save checkpoint, then expire lease -> worker-b reclaims & old holder rejected
    let c1 = queue
        .claim_next("worker-a", 1_000, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c1.job_id, jid1);
    let renewed = queue
        .renew_lease(&c1.job_id, &c1.lease_token, 1_500, 1_000)
        .await
        .unwrap();
    assert_eq!(renewed, 2_500);
    queue
        .save_checkpoint(&c1.job_id, &c1.lease_token, "{\"cursor\":50}", 1_600)
        .await
        .unwrap();

    // At t=3_000, worker-a's lease (2_500) is expired -> worker-b claims and sees checkpoint!
    let c2 = queue
        .claim_next("worker-b", 3_000, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c2.job_id, jid1);
    assert_eq!(c2.checkpoint_json.as_deref(), Some("{\"cursor\":50}"));
    assert_ne!(c1.lease_token, c2.lease_token);

    // Old holder worker-a is rejected on renew and complete
    assert!(matches!(
        queue
            .renew_lease(&c1.job_id, &c1.lease_token, 3_100, 1_000)
            .await,
        Err(QueueError::StaleLease(_))
    ));
    assert!(matches!(
        queue.complete_job(&c1.job_id, &c1.lease_token, 3_100).await,
        Err(QueueError::StaleLease(_))
    ));

    // 3. Waiting releases execution slot so another job can run immediately
    let (jid2, _) = queue
        .enqueue(
            EnqueueRequest {
                kind: "report".to_owned(),
                priority: 1,
                idempotency_key: None,
                payload_json: "{}".to_owned(),
                run_after_ms: 3_000,
                max_attempts: 2,
            },
            3_000,
        )
        .await
        .unwrap();
    assert_eq!(queue.running_count().await.unwrap(), 1);
    queue
        .enter_waiting(&c2.job_id, &c2.lease_token, 3_100)
        .await
        .unwrap();
    assert_eq!(queue.running_count().await.unwrap(), 0);

    // Another job claims the freed slot
    let c_other = queue
        .claim_next("worker-c", 3_100, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c_other.job_id, jid2);
    assert_eq!(queue.running_count().await.unwrap(), 1);

    // 4. Cancel stops further progress from the active lease holder
    queue.cancel_job(&c_other.job_id, 3_200).await.unwrap();
    assert!(matches!(
        queue
            .complete_job(&c_other.job_id, &c_other.lease_token, 3_250)
            .await,
        Err(QueueError::StaleLease(_))
    ));
    assert_eq!(
        queue.get_job(&c_other.job_id).await.unwrap().status,
        "canceled"
    );

    // 5. Resume waiting job, then simulate restart recovery preserving checkpoint
    queue.resume_waiting(&jid1, 3_300).await.unwrap();
    let c3 = queue
        .claim_next("worker-d", 3_300, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c3.job_id, jid1);
    assert_eq!(queue.recover_on_restart(3_400).await.unwrap(), 1);
    let snap = queue.get_job(&jid1).await.unwrap();
    assert_eq!(snap.status, "pending");
    assert_eq!(snap.checkpoint_json.as_deref(), Some("{\"cursor\":50}"));

    // 6. Exponential backoff -> dead_letter -> manual retry -> succeeded
    let (jid3, _) = queue
        .enqueue(
            EnqueueRequest {
                kind: "webhook".to_owned(),
                priority: 20,
                idempotency_key: None,
                payload_json: "{}".to_owned(),
                run_after_ms: 4_000,
                max_attempts: 2,
            },
            4_000,
        )
        .await
        .unwrap();
    let a1 = queue
        .claim_next("worker-e", 4_000, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(a1.job_id, jid3);
    let st1 = queue
        .fail_job(&a1.job_id, &a1.lease_token, "timeout-1", 4_100, 500)
        .await
        .unwrap();
    assert_eq!(st1, "pending");
    // Cannot claim before backoff expires (4_100 + 500 = 4_600)
    assert!(
        queue
            .claim_next("worker-e", 4_500, 1_000)
            .await
            .unwrap()
            .is_none()
            || queue.get_job(&jid3).await.unwrap().run_after_ms == 4_600
    );

    let a2 = queue
        .claim_next("worker-e", 4_600, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(a2.job_id, jid3);
    let st2 = queue
        .fail_job(&a2.job_id, &a2.lease_token, "timeout-2", 4_700, 500)
        .await
        .unwrap();
    assert_eq!(st2, "dead_letter");

    queue.manual_retry_dead_letter(&jid3, 5_000).await.unwrap();
    let a3 = queue
        .claim_next("worker-e", 5_000, 1_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(a3.job_id, jid3);
    assert_eq!(a3.attempts, 1);
    queue
        .complete_job(&a3.job_id, &a3.lease_token, 5_100)
        .await
        .unwrap();
    assert_eq!(queue.get_job(&jid3).await.unwrap().status, "succeeded");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c03_outbox_delivery_idempotency_across_crash_and_replay() {
    let dir = temp_dir("c03");
    let pool = DbPool::open(&dir.join("q3.db"), 1, 32).unwrap();
    let queue = JobQueue::new(pool.clone());

    // Seed an instance and write a transactional kv + outbox event
    pool.write(|conn| {
        conn.execute(
            "INSERT INTO instances (instance_uid, created_at) VALUES ('inst-12', '2026-12-13T00:00:00Z')",
            [],
        )?;
        let inst_id: i64 = conn.query_row(
            "SELECT id FROM instances WHERE instance_uid = 'inst-12'",
            [],
            |r| r.get(0),
        )?;
        write_kv_transactional(
            conn,
            inst_id,
            "req-outbox-1",
            "actor-1",
            "k-outbox",
            "v-outbox",
            "evt-outbox-1",
            false,
        )?;
        Ok(())
    })
    .await
    .unwrap();

    let delivered_counter = Arc::new(AtomicUsize::new(0));

    // 1. First delivery simulates a crash BEFORE marking outbox_events.status = 'delivered'
    let c1 = delivered_counter.clone();
    let n1 = queue
        .deliver_pending_outbox(1_000, true, move |_| {
            c1.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .unwrap();
    assert_eq!(n1, 1);
    assert_eq!(delivered_counter.load(Ordering::SeqCst), 1);

    // 2. Restart replay sees outbox_events still 'pending', but outbox_deliveries prevents double effect!
    let c2 = delivered_counter.clone();
    let n2 = queue
        .deliver_pending_outbox(2_000, false, move |_| {
            c2.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .unwrap();
    assert_eq!(n2, 0);
    assert_eq!(delivered_counter.load(Ordering::SeqCst), 1);

    // 3. Subsequent poll sees 0 pending events
    let c3 = delivered_counter.clone();
    let n3 = queue
        .deliver_pending_outbox(3_000, false, move |_| {
            c3.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .unwrap();
    assert_eq!(n3, 0);
    assert_eq!(delivered_counter.load(Ordering::SeqCst), 1);

    let _ = fs::remove_dir_all(&dir);
}
