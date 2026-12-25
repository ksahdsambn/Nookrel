//! T151 Adapter Integration Tests:
//! All 12 PRD §14.3#3 metrics, 7-part §13.4#13 storage breakdown, 75%/90% tiered
//! alerts, degraded-compute protection, bounded sanitized log/trace ring with
//! secret canary scrubbing, and multi-dimensional security audit query.

use nookrel_adapters::backup_service::{BackupService, ephemeral_backup_keyring};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::{FailPoint, FileStore};
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::observability::{
    AuditQueryFilter, LogQueryFilter, OpsStatusError, OpsStatusService, redact_secrets,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_contracts::backup::{BackupKind, UpdateBackupConfigRequest};
use nookrel_contracts::ops::{SetDegradedModeRequest, SimulateAnomalyRequest};
use rusqlite::params;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t151-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_user(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    role: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let r = role.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t151', 'T151 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'pw_hash_151', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, r, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t151_runtime_status_12_metrics_alerts_sanitized_logs_and_audit_query() {
    let root = temp_dir("core");
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    fs::create_dir_all(&data_dir).expect("mkdir data");
    fs::create_dir_all(&backup_dir).expect("mkdir backups");

    let pool = DbPool::open(&data_dir.join("nookrel.db"), 1, 32).expect("open db");
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance = GovernanceService::new(pool.clone(), hasher, sessions, &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let projects = ProjectService::new(pool.clone());
    let backups = BackupService::new(
        pool.clone(),
        file_store.clone(),
        governance,
        ephemeral_backup_keyring().expect("key"),
        &data_dir,
    )
    .with_default_dirs(Some(backup_dir.clone()), None, None);
    let ops = OpsStatusService::new(
        pool.clone(),
        file_store.clone(),
        &data_dir,
        Some(backup_dir.clone()),
    );

    let now_ms = 1_771_000_000_000i64;
    let root_id = seed_user(&pool, "usr-root-151", "root151", "root_admin", now_ms).await;
    let _mem_id = seed_user(&pool, "usr-mem-151", "mem151", "member", now_ms).await;

    // Non-admin MUST be denied
    assert!(matches!(
        ops.get_runtime_status("usr-mem-151", "req-deny-st", now_ms)
            .await,
        Err(OpsStatusError::Forbidden(_))
    ));
    assert!(matches!(
        ops.query_logs("usr-mem-151", LogQueryFilter::default(), "req-deny-log")
            .await,
        Err(OpsStatusError::Forbidden(_))
    ));
    assert!(matches!(
        ops.query_audit("usr-mem-151", AuditQueryFilter::default(), "req-deny-aud")
            .await,
        Err(OpsStatusError::Forbidden(_))
    ));

    // Verify enhanced redact_secrets scrubs all canary patterns
    let scrubbed = redact_secrets(
        "Authorization: Bearer sk-test-secret-canary-9999 nk_rest_123456 nkr_rec_abcdef Cookie: nookrel_session=nks_xyz",
    );
    assert!(!scrubbed.contains("sk-test-secret-canary-9999"));
    assert!(!scrubbed.contains("nk_rest_123456"));
    assert!(!scrubbed.contains("nkr_rec_abcdef"));
    assert!(!scrubbed.contains("nks_xyz"));
    assert!(scrubbed.contains("[REDACTED]"));

    // Seed project, file attachment, published backup, jobs, model runs, and multi-dim audit logs
    backups
        .update_config(
            "usr-root-151",
            UpdateBackupConfigRequest {
                backup_dir: Some(backup_dir.to_string_lossy().to_string()),
                replication_target_dir: Some(String::new()),
                offline_export_dir: Some(root.join("offline").to_string_lossy().to_string()),
                retention_days: Some(30),
                full_interval_hours: Some(24),
                incremental_interval_mins: Some(30),
                require_replication: Some(false),
            },
            "req-cfg-151",
            now_ms,
        )
        .await
        .expect("cfg");
    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-151",
            "req-proj-151",
            CreateProjectInput {
                name: "Ops Metrics Project".to_owned(),
                description: "Metrics & Audit".to_owned(),
                icon: "activity".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    let _f = file_store
        .store_stream_with_failpoint(
            "usr-root-151",
            &puid,
            None,
            "metrics.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(vec![0x55u8; 4096]),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store file");
    let bak = backups
        .run_backup(
            "usr-root-151",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-bak-151",
            now_ms + 1_000,
        )
        .await
        .expect("run backup");
    assert_eq!(bak.status, "published");

    pool.write({
        let puid_c = puid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO job_queue (job_id, kind, priority, status, payload_json, run_after_ms, created_at_ms, updated_at_ms)
                 VALUES ('job-p-151', 'reindex', 1, 'pending', '{}', ?1, ?1, ?1)",
                params![now_ms - 5_000],
            )?;
            conn.execute(
                "INSERT INTO job_queue (job_id, kind, priority, status, payload_json, run_after_ms, created_at_ms, updated_at_ms)
                 VALUES ('job-f-151', 'export', 1, 'failed', '{}', ?1, ?1, ?1)",
                params![now_ms - 4_000],
            )?;
            conn.execute(
                "INSERT INTO ai_model_runs (run_uid, request_id, actor_uid, project_uid, purpose, model_uid, adapter_kind, target_host, status, total_tokens, created_at_ms)
                 VALUES ('run-ok-151', 'req-ai-1', 'usr-root-151', ?1, 'chat', 'mdl-1', 'openai_compatible', 'api.test', 'completed', 2500, ?2)",
                params![puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO ai_model_runs (run_uid, request_id, actor_uid, project_uid, purpose, model_uid, adapter_kind, target_host, status, total_tokens, created_at_ms)
                 VALUES ('run-fail-151', 'req-ai-2', 'usr-root-151', ?1, 'chat', 'mdl-1', 'openai_compatible', 'api.test', 'failed', 100, ?2)",
                params![puid_c, now_ms + 500],
            )?;
            conn.execute(
                "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                 VALUES ('req-agent-audit-151', 'agt-ops-151', 'agent.task_update', 'allowed', ?1, '2026-02-01T10:00:00Z')",
                params![format!("project_uid={puid_c},token=nk_secret_agent_999")],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed metrics & audit");

    // Record telemetry samples
    ops.record_http_request(
        "req-lat-1",
        "GET",
        "/api/v1/projects",
        200,
        12.5,
        Some("usr-root-151".to_owned()),
        "http",
        "ok",
        now_ms + 1_100,
    );
    ops.record_http_request(
        "req-lat-2",
        "POST",
        "/api/v1/docs/d1/save",
        409,
        45.0,
        Some("usr-root-151".to_owned()),
        "http",
        "version conflict",
        now_ms + 1_200,
    );
    ops.record_sqlite_busy_wait(18);
    ops.record_render_duration(320.0);

    // 1. Inspect all 12 metrics + 7-part storage breakdown!
    let status = ops
        .get_runtime_status("usr-root-151", "req-status-151", now_ms + 2_000)
        .await
        .expect("get status");
    assert_eq!(status.http_latency_ms.sample_count, 2);
    assert!(status.http_latency_ms.max >= 45.0);
    assert_eq!(status.error_rate.total_requests, 2);
    assert_eq!(status.error_rate.error_4xx_count, 1);
    assert_eq!(status.save_conflicts.count, 1);
    assert_eq!(status.queue_backlog.pending_count, 1);
    assert_eq!(status.queue_backlog.dead_letter_count, 1);
    assert_eq!(status.model_usage.call_count, 2);
    assert_eq!(status.model_usage.failure_count, 1);
    assert!(status.model_usage.total_cost_cents >= 2);
    assert_eq!(status.sqlite_lock_waits.busy_wait_count, 1);
    assert_eq!(status.sqlite_lock_waits.max_wait_ms, 18);
    assert_eq!(status.render_duration_ms.count, 1);
    assert!(status.storage.main_db_bytes > 0);
    assert!(status.storage.attachments_bytes >= 4096);
    assert!(status.storage.backups_bytes > 0);
    assert_eq!(status.storage.warning_threshold_pct, 75);
    assert_eq!(status.storage.critical_threshold_pct, 90);
    assert!(status.backup_freshness.healthy);
    assert!(!status.backup_freshness.stale);
    assert_eq!(
        status.backup_freshness.latest_published_id.as_deref(),
        Some(bak.backup_id.as_str())
    );

    // 2. Trigger storage_warning (75%) then storage_critical (90%) with embedded secret canary!
    let warn_res = ops
        .simulate_anomaly(
            "usr-root-151",
            SimulateAnomalyRequest {
                kind: "storage_warning".to_owned(),
                detail: Some("headroom check".to_owned()),
            },
            "req-warn-151",
            now_ms + 3_000,
        )
        .await
        .expect("sim warning");
    assert_eq!(warn_res.alert.severity, "warning");
    assert!(!ops.is_compute_degraded());

    let crit_res = ops
        .simulate_anomaly(
            "usr-root-151",
            SimulateAnomalyRequest {
                kind: "storage_critical".to_owned(),
                detail: Some("Authorization: Bearer sk-test-secret-canary-9999".to_owned()),
            },
            "req-t151-canary-trace",
            now_ms + 4_000,
        )
        .await
        .expect("sim critical");
    assert_eq!(crit_res.alert.severity, "critical");
    assert!(ops.is_compute_degraded());

    let st_crit = ops
        .get_runtime_status("usr-root-151", "req-st-crit", now_ms + 4_100)
        .await
        .expect("status crit");
    assert!(st_crit.storage.usage_pct >= 90.0);
    assert!(st_crit.storage.heavy_jobs_paused);
    assert!(st_crit.degraded_compute.active);
    assert!(st_crit.degraded_compute.normal_rw_available);
    assert!(st_crit.degraded_compute.restore_available);

    // 3. Query sanitized logs & multi-dim audit by exact request_id -> zero raw canary!
    let logs = ops
        .query_logs(
            "usr-root-151",
            LogQueryFilter {
                request_id: Some("req-t151-canary-trace".to_owned()),
                level: None,
                component: None,
                limit: 50,
            },
            "req-qlog-151",
        )
        .await
        .expect("query logs");
    assert!(logs.total >= 1);
    for item in &logs.items {
        assert!(item.sanitized);
        assert!(!item.message.contains("sk-test-secret-canary-9999"));
        assert!(item.message.contains("[REDACTED]"));
    }

    let aud_by_rid = ops
        .query_audit(
            "usr-root-151",
            AuditQueryFilter {
                request_id: Some("req-t151-canary-trace".to_owned()),
                limit: 50,
                ..AuditQueryFilter::default()
            },
            "req-qaud-151",
        )
        .await
        .expect("query audit by rid");
    assert_eq!(aud_by_rid.items.len(), 1);
    assert!(
        !aud_by_rid.items[0]
            .detail_json
            .contains("sk-test-secret-canary-9999")
    );
    assert!(aud_by_rid.items[0].detail_json.contains("[REDACTED]"));

    // Multi-dimensional audit filter by agent_id + project_uid (also verifying RFC3339 parsing!)
    let aud_agent = ops
        .query_audit(
            "usr-root-151",
            AuditQueryFilter {
                agent_id: Some("agt-ops-151".to_owned()),
                project_uid: Some(puid.clone()),
                limit: 50,
                ..AuditQueryFilter::default()
            },
            "req-qaud-agent",
        )
        .await
        .expect("query audit by agent & project");
    assert_eq!(aud_agent.items.len(), 1);
    assert_eq!(aud_agent.items[0].actor_type, "agent");
    assert!(aud_agent.items[0].created_at_ms > 0);
    assert!(
        !aud_agent.items[0]
            .detail_json
            .contains("nk_secret_agent_999")
    );

    // 4. Ack alert & exit degraded mode
    ops.ack_alert(
        "usr-root-151",
        "alert-storage-critical",
        "req-ack",
        now_ms + 5_000,
    )
    .await
    .expect("ack alert");
    let st_acked = ops
        .get_runtime_status("usr-root-151", "req-st-ack", now_ms + 5_100)
        .await
        .expect("status after ack");
    assert!(
        st_acked
            .alerts
            .iter()
            .any(|a| a.id == "alert-storage-critical" && a.acknowledged)
    );

    let cleared = ops
        .set_degraded_mode(
            "usr-root-151",
            SetDegradedModeRequest {
                active: false,
                reason: None,
            },
            "req-deg-off",
            now_ms + 6_000,
        )
        .await
        .expect("disable degraded mode");
    assert!(!cleared.active);
    assert!(!ops.is_compute_degraded());

    let _ = fs::remove_dir_all(&root);
}
