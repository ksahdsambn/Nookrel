use nookrel_adapters::db::{MIGRATIONS, configure_connection, run_migrations};
use nookrel_adapters::observability::{
    RotatingRedactedLogger, record_denied_audit, write_kv_transactional,
};
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t011-{}-{}-{}",
        name,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn c01_rotating_redacted_logs_preserve_audit_and_hide_secrets() {
    let dir = temp_dir("logs");
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn, false).unwrap();
    run_migrations(&mut conn, MIGRATIONS, None).unwrap();

    record_denied_audit(
        &conn,
        "req-deny-1",
        "viewer-1",
        "project.delete",
        "forbidden",
    )
    .unwrap();

    let logger = RotatingRedactedLogger::new(&dir, "nookrel.log", 120, 2).unwrap();
    for i in 0..10 {
        logger
            .log_line(&format!(
                "req={i} Authorization: Bearer super-secret-jwt-{i} password=MySecretPass{i} api_key=sk-1234567890abcdef{i}"
            ))
            .unwrap();
    }

    // Bounded number of rotated files (active + at most 2 rotated)
    let files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(files.len() <= 3, "expected <= 3 files, got {}", files.len());

    // Zero sample secrets in any log file
    for f in &files {
        let text = fs::read_to_string(f).unwrap();
        assert!(!text.contains("super-secret-jwt"));
        assert!(!text.contains("MySecretPass"));
        assert!(!text.contains("sk-1234567890abcdef"));
        assert!(text.contains("[REDACTED]"));
    }

    // Log rotation did NOT delete or alter database audit records
    let audit_cnt: i64 = conn
        .query_row("SELECT COUNT(1) FROM audit_logs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(audit_cnt, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn c02_transactional_commit_rollback_outbox_and_append_only_audit() {
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn, false).unwrap();
    run_migrations(&mut conn, MIGRATIONS, None).unwrap();

    conn.execute(
        "INSERT INTO instances (instance_uid, created_at) VALUES ('i1', '2026-12-13T00:00:00Z')",
        [],
    )
    .unwrap();
    let inst_id: i64 = conn
        .query_row(
            "SELECT id FROM instances WHERE instance_uid='i1'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    // 1. Committed transaction: data, business_events, outbox_events, audit_logs all present
    let committed = write_kv_transactional(
        &mut conn,
        inst_id,
        "k-ok",
        "v-ok",
        "req-commit-1",
        "admin-1",
        "evt-commit-1",
        false,
    )
    .unwrap();
    assert!(committed);

    let ev_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM business_events WHERE request_id = 'req-commit-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let outbox_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM outbox_events WHERE event_uid = 'evt-commit-1' AND status = 'pending'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_cnt, 1);
    assert_eq!(outbox_cnt, 1);

    // 2. Rolled-back transaction: zero data, zero business_events, zero outbox_events
    let rolled_back = write_kv_transactional(
        &mut conn,
        inst_id,
        "k-abort",
        "v-abort",
        "req-abort-1",
        "admin-1",
        "evt-abort-1",
        true,
    )
    .unwrap();
    assert!(!rolled_back);

    let abort_ev: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM business_events WHERE request_id = 'req-abort-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let abort_outbox: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM outbox_events WHERE event_uid = 'evt-abort-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(abort_ev, 0);
    assert_eq!(abort_outbox, 0);

    // 3. Denied action recorded in audit_logs, and audit_logs rejects UPDATE and DELETE
    record_denied_audit(&conn, "req-deny-2", "viewer-2", "kv.delete", "forbidden").unwrap();
    let deny_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM audit_logs WHERE request_id = 'req-deny-2' AND outcome = 'denied'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(deny_cnt, 1);

    assert!(
        conn.execute("UPDATE audit_logs SET outcome = 'tampered'", [])
            .is_err()
    );
    assert!(conn.execute("DELETE FROM audit_logs", []).is_err());
}
