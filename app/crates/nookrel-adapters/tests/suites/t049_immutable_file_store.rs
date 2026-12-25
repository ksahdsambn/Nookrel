//! Integration tests for T049: Immutable local private file storage,
//! streaming BLAKE3+SHA-256 manifests, version pointers, same-name new version
//! preserving old version readability, silent cross-project dedup without leakage,
//! path traversal & symlink rejection, logical-resource authz, derived deps,
//! and crash-consistency fault injection (BeforeSync / BeforePublish / BeforeCommit).

use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::{FailPoint, FileStore, FileStoreError};
use rusqlite::params;
use std::fs;
use time::OffsetDateTime;

fn setup_pool_and_projects() -> (std::path::PathBuf, std::sync::Arc<DbPool>, FileStore) {
    let dir = std::env::temp_dir().join(format!(
        "nk-t049-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("t049.db");
    let pool = DbPool::open(&db_path, 2, 16).unwrap();
    let store = FileStore::new(pool.clone(), &dir);
    (dir, pool, store)
}

#[tokio::test]
async fn t049_immutable_versions_dedup_traversal_symlink_and_fault_injection() {
    let (dir, pool, store) = setup_pool_and_projects();
    let now = 1_760_000_000_000_i64;

    // Seed two users, two projects & memberships: alice in P1, bob in P2
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_alice', 'alice', 'alice', 'h1', '2026-01-01', '2026-01-01')",
            [],
        )?;
        let uid_a = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_bob', 'bob', 'bob', 'h2', '2026-01-01', '2026-01-01')",
            [],
        )?;
        let uid_b = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_a', 'Proj A', ?1, ?2)",
            params![uid_a, now],
        )?;
        let pid_a = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_b', 'Proj B', ?1, ?2)",
            params![uid_b, now],
        )?;
        let pid_b = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role)
             VALUES (?1, 'usr_alice', 'human', 'project_admin')",
            params![pid_a],
        )?;
        conn.execute(
            "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role)
             VALUES (?1, 'usr_bob', 'human', 'project_admin')",
            params![pid_b],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // 1. Upload v1 of report.txt in Proj A
    let v1_bytes = b"Version 1 immutable payload".to_vec();
    let v1 = store
        .store_stream_with_failpoint(
            "usr_alice",
            "prj_a",
            None,
            "report.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            &v1_bytes[..],
            now,
            FailPoint::None,
        )
        .await
        .unwrap();
    assert_eq!(v1.version_no, 1);
    assert!(
        store
            .verify_blob_integrity(&v1.blake3_hex, &v1.sha256_hex)
            .unwrap()
    );

    // 2. Upload same name, DIFFERENT content -> v2 created, v1 STILL readable!
    let v2_bytes = b"Version 2 updated immutable payload".to_vec();
    let v2 = store
        .store_stream_with_failpoint(
            "usr_alice",
            "prj_a",
            None,
            "report.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            &v2_bytes[..],
            now + 1000,
            FailPoint::None,
        )
        .await
        .unwrap();
    assert_eq!(v2.file_uid, v1.file_uid);
    assert_eq!(v2.version_no, 2);
    assert_ne!(v2.blake3_hex, v1.blake3_hex);

    let (_, read_v1) = store
        .read_authorized_bytes("usr_alice", "prj_a", &v1.file_uid, Some(&v1.version_uid))
        .await
        .unwrap();
    assert_eq!(read_v1, v1_bytes);
    let (_, read_cur) = store
        .read_authorized_bytes("usr_alice", "prj_a", &v1.file_uid, None)
        .await
        .unwrap();
    assert_eq!(read_cur, v2_bytes);

    // 3. Cross-project same content -> physically deduplicated, distinct file_uid, NO cross-project leak!
    let bob_v1 = store
        .store_stream_with_failpoint(
            "usr_bob",
            "prj_b",
            None,
            "copy.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            &v1_bytes[..],
            now + 2000,
            FailPoint::None,
        )
        .await
        .unwrap();
    assert_eq!(bob_v1.blake3_hex, v1.blake3_hex);
    assert_ne!(bob_v1.file_uid, v1.file_uid);

    // Verify only 2 distinct physical blobs exist in file_blobs (v1 deduped across P1 & P2, plus v2)
    let blob_count: i64 = pool
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM file_blobs", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(blob_count, 2);

    // Bob CANNOT download Alice's file in Proj A (logical-resource authz -> uniform NotFound!)
    let unauth = store
        .read_authorized_bytes("usr_bob", "prj_a", &v1.file_uid, None)
        .await;
    assert!(matches!(unauth, Err(FileStoreError::NotFound)));

    // 4. Path traversal rejected
    for bad in ["../etc/passwd", "a/b.txt", "a\\b.txt", "..", "foo\0bar.txt"] {
        let res = store
            .store_stream_with_failpoint(
                "usr_alice",
                "prj_a",
                None,
                bad,
                "text/plain",
                "text/plain",
                "stored",
                "ok",
                "",
                "{}",
                &b"bad"[..],
                now + 3000,
                FailPoint::None,
            )
            .await;
        assert!(
            matches!(res, Err(FileStoreError::InvalidPath(_))),
            "expected InvalidPath for {bad}"
        );
    }

    // 5. Register derived dependency
    let dep = store
        .register_derived_dep(
            &v2.version_uid,
            "text_preview",
            "previews/v2.txt",
            &v2.blake3_hex,
            now + 3500,
        )
        .await
        .unwrap();
    let deps = store.list_derived_deps(&v2.version_uid).await.unwrap();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].dep_uid, dep.dep_uid);

    // 6. Crash-consistency fault injection at all 3 boundaries: BeforeSync, BeforePublish, BeforeCommit
    for (fp, payload) in [
        (FailPoint::BeforeSync, b"fail-before-sync-unique".as_slice()),
        (
            FailPoint::BeforePublish,
            b"fail-before-publish-unique".as_slice(),
        ),
        (
            FailPoint::BeforeCommit,
            b"fail-before-commit-unique".as_slice(),
        ),
    ] {
        let res = store
            .store_stream_with_failpoint(
                "usr_alice",
                "prj_a",
                None,
                "report.txt",
                "text/plain",
                "text/plain",
                "stored",
                "ok",
                "",
                "{}",
                payload,
                now + 4000,
                fp,
            )
            .await;
        assert!(matches!(res, Err(FileStoreError::InjectedFault(_))));

        // Ensure zero partial files left in staging and current version is STILL v2!
        let stg_entries: Vec<_> = fs::read_dir(store.staging_dir()).unwrap().collect();
        assert_eq!(
            stg_entries.len(),
            0,
            "staging must have zero partial files after {fp:?}"
        );
        let (cur_meta, cur_data) = store
            .read_authorized_bytes("usr_alice", "prj_a", &v1.file_uid, None)
            .await
            .unwrap();
        assert_eq!(cur_meta.version_no, 2);
        assert_eq!(cur_data, v2_bytes);
    }

    // 7. Symlink rejection on Unix (Linux build server)
    #[cfg(unix)]
    {
        let sym_target = dir.join("outside_secret.txt");
        fs::write(&sym_target, b"secret").unwrap();
        let fake_hash = "deadbeef00112233445566778899aabbccddeeff00112233445566778899aabb";
        let blob_dir = store.blobs_dir().join("de").join("ad");
        fs::create_dir_all(&blob_dir).unwrap();
        let sym_path = blob_dir.join(fake_hash);
        std::os::unix::fs::symlink(&sym_target, &sym_path).unwrap();
        let res = store.verify_blob_integrity(fake_hash, fake_hash);
        assert!(matches!(res, Err(FileStoreError::SymlinkRejected(_))));
    }

    let _ = fs::remove_dir_all(&dir);
}
