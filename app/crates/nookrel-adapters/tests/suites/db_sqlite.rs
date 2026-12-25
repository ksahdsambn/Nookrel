use nookrel_adapters::db::{
    DbError, DbPool, MIGRATIONS, Migration, configure_connection, inspect_pragmas, run_migrations,
    schema_signature,
};
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn temp_db_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t009-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp db dir");
    dir
}

#[test]
fn c01_sqlite_version_fts5_pragmas_and_foreign_keys() {
    let dir = temp_db_dir("c01");
    let db_path = dir.join("nookrel.db");
    let mut conn = Connection::open(&db_path).unwrap();
    configure_connection(&conn, false).unwrap();
    run_migrations(&mut conn, MIGRATIONS, None).unwrap();

    let p = inspect_pragmas(&conn).unwrap();
    assert_eq!(p.sqlite_version, "3.55.0");
    assert_eq!(p.journal_mode, "wal");
    assert_eq!(p.synchronous, 2); // FULL
    assert_eq!(p.foreign_keys, 1);
    assert_eq!(p.cache_size, -2048);
    assert_eq!(p.temp_store, 1); // FILE
    assert_eq!(p.busy_timeout, 5000);
    assert!(p.has_fts5);

    // Foreign key enforcement must reject orphan kv_records row
    let orphan = conn.execute(
        "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at) VALUES (9999, 'k', 'v', '2026-12-13T00:00:00Z')",
        [],
    );
    assert!(orphan.is_err());

    drop(conn);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn c02_migrations_snapshot_upgrade_idempotency_and_rollback() {
    let dir = temp_db_dir("c02");
    let fresh_path = dir.join("fresh.db");
    let snap_path = dir.join("snapshot-v1.db");

    // 1. Fresh DB migrated directly to latest (V002)
    let mut fresh = Connection::open(&fresh_path).unwrap();
    configure_connection(&fresh, false).unwrap();
    let applied_fresh = run_migrations(&mut fresh, MIGRATIONS, None).unwrap();
    assert_eq!(applied_fresh, MIGRATIONS.len());
    // Repeat migration is idempotent (0 newly applied)
    assert_eq!(run_migrations(&mut fresh, MIGRATIONS, None).unwrap(), 0);

    // 2. Baseline snapshot at V001 with real data
    let mut snap = Connection::open(&snap_path).unwrap();
    configure_connection(&snap, false).unwrap();
    assert_eq!(run_migrations(&mut snap, MIGRATIONS, Some(1)).unwrap(), 1);
    snap.execute(
        "INSERT INTO instances (instance_uid, created_at) VALUES ('inst-snap', '2026-12-13T00:00:00Z')",
        [],
    )
    .unwrap();
    let inst_id: i64 = snap
        .query_row(
            "SELECT id FROM instances WHERE instance_uid = 'inst-snap'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    snap.execute(
        "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at) VALUES (?1, 'legacy-k', 'legacy-v', '2026-12-13T00:00:00Z')",
        [inst_id],
    )
    .unwrap();

    // Upgrade snapshot from V001 -> latest
    assert_eq!(
        run_migrations(&mut snap, MIGRATIONS, None).unwrap(),
        MIGRATIONS.len() - 1
    );
    assert_eq!(run_migrations(&mut snap, MIGRATIONS, None).unwrap(), 0);

    // Old data remains readable with new compatible column default
    let (val, note): (String, String) = snap
        .query_row(
            "SELECT record_val, note FROM kv_records WHERE record_key = 'legacy-k'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(val, "legacy-v");
    assert_eq!(note, "");

    // Structural equivalence between fresh DB and upgraded snapshot DB
    assert_eq!(
        schema_signature(&fresh).unwrap(),
        schema_signature(&snap).unwrap()
    );

    // 3. Failing migration rolls back atomically without corrupting version table
    let bad_migrations = [Migration {
        version: 99,
        name: "099_intentional_fail",
        sql: "CREATE TABLE temp_bad (x INT); INSERT INTO nonexistent_table VALUES (1);",
    }];
    assert!(matches!(
        run_migrations(&mut snap, &bad_migrations, None),
        Err(DbError::Migration { version: 99, .. })
    ));
    let v99_count: i64 = snap
        .query_row(
            "SELECT COUNT(1) FROM schema_migrations WHERE version = 99",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(v99_count, 0);

    drop(fresh);
    drop(snap);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c03_pool_concurrency_batching_wal_checkpoint_fts5_backup_and_nonblocking() {
    let dir = temp_db_dir("c03");
    let db_path = dir.join("nookrel.db");
    let backup_path = dir.join("nookrel-backup.db");

    let pool = DbPool::open(&db_path, 2, 128).unwrap();

    // Seed instance
    let inst_id = pool
        .write(|conn| {
            conn.execute(
                "INSERT INTO instances (instance_uid, created_at) VALUES ('inst-1', '2026-12-13T00:00:00Z')",
                [],
            )?;
            Ok(conn.last_insert_rowid())
        })
        .await
        .unwrap();

    // 1. Concurrent writers serialized cleanly with zero lost commits
    let mut handles = Vec::new();
    for i in 0..20 {
        let p = pool.clone();
        handles.push(tokio::spawn(async move {
            p.write(move |conn| {
                conn.execute(
                    "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at) VALUES (?1, ?2, ?3, '2026-12-13T00:00:00Z')",
                    rusqlite::params![inst_id, format!("concurrent-{i}"), format!("val-{i}")],
                )?;
                Ok(())
            })
            .await
        }));
    }
    for h in handles {
        h.await.unwrap().unwrap();
    }

    // 2. Batch writer splits 55 rows into batches of 10
    let batch_items: Vec<usize> = (0..55).collect();
    let written = pool
        .write_in_batches(batch_items, 10, move |tx, i| {
            tx.execute(
                "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at) VALUES (?1, ?2, ?3, '2026-12-13T00:00:00Z')",
                rusqlite::params![inst_id, format!("batch-{i}"), format!("bval-{i}")],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(written, 55);

    // 3. FTS5 insert and query
    pool.write(|conn| {
        conn.execute(
            "INSERT INTO fts_items (title, body) VALUES ('Nookrel 架构文档', 'SQLite WAL single process workspace')",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let fts_hits: i64 = pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(1) FROM fts_items WHERE fts_items MATCH 'SQLite'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(fts_hits, 1);

    // 4. Async event loop is NOT blocked while a slow synchronous DB write runs
    let slow_pool = pool.clone();
    let slow_write = tokio::spawn(async move {
        slow_pool
            .write(|_conn| {
                std::thread::sleep(Duration::from_millis(120));
                Ok(())
            })
            .await
    });
    let t0 = Instant::now();
    tokio::time::sleep(Duration::from_millis(15)).await;
    let tick_ms = t0.elapsed().as_millis();
    assert!(
        tick_ms < 80,
        "async timer was blocked by sync DB write ({tick_ms}ms)"
    );
    slow_write.await.unwrap().unwrap();

    // 5. WAL checkpoint truncates cleanly when readers finish
    let cp = pool.checkpoint_truncate().await.unwrap();
    assert_eq!(cp.busy, 0);

    // 6. Online backup produces a consistent readable copy
    pool.online_backup_to(backup_path.clone()).await.unwrap();
    let backup_conn = Connection::open(&backup_path).unwrap();
    let backup_count: i64 = backup_conn
        .query_row("SELECT COUNT(1) FROM kv_records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(backup_count, 75);
    drop(backup_conn);

    // 7. Close pool & reopen (restart durability)
    drop(pool);
    let pool2 = DbPool::open(&db_path, 1, 64).unwrap();
    let total: i64 = pool2
        .read(|conn| Ok(conn.query_row("SELECT COUNT(1) FROM kv_records", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(total, 75);
    drop(pool2);

    let _ = fs::remove_dir_all(&dir);
}
