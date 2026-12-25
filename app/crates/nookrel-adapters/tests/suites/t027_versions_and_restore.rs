use nookrel_adapters::db::DbPool;
use nookrel_adapters::versioning::VersioningService;
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t027-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_and_c02_immutable_versions_named_snapshots_diff_and_conditional_batch_restore() {
    let dir = temp_dir("c01");
    let pool = DbPool::open(&dir.join("ver.db"), 1, 16).unwrap();
    let svc = VersioningService::new(pool.clone());

    // 1. Seed resource A & B
    svc.create_versioned_resource("doc:A", "Doc A", "line1\nline2", "u-alice", 1_000)
        .await
        .unwrap();
    svc.create_versioned_resource("doc:B", "Doc B", "orig-B", "u-alice", 1_000)
        .await
        .unwrap();

    // 2. Short-window unnamed saves by same author coalesce, while NAMED snapshot is NEVER auto-merged!
    svc.save_version("doc:A", "line1\nline2-edit1", "u-alice", None, 1_500)
        .await
        .unwrap(); // v2 (within 5_000ms of v1 -> coalesces with v1)
    svc.save_version(
        "doc:A",
        "line1\nline2-milestone",
        "u-alice",
        Some("Milestone 1"),
        2_000,
    )
    .await
    .unwrap(); // v3 (named -> NEVER coalesced!)
    svc.save_version("doc:A", "line1\nline2-after", "u-alice", None, 2_500)
        .await
        .unwrap(); // v4 (after named -> separate entry!)

    let hist = svc.list_history("doc:A", 5_000).await.unwrap();
    assert_eq!(hist.len(), 3);
    assert_eq!(hist[0].merged_count, 2); // v1+v2 coalesced
    assert_eq!(hist[1].snapshot_name.as_deref(), Some("Milestone 1"));
    assert_eq!(hist[1].merged_count, 1);
    assert_eq!(hist[2].version_num, 4);

    // 3. Immutable trigger blocks UPDATE/DELETE on resource_versions
    let upd_blocked = pool
        .write(|conn| {
            Ok(conn
                .execute(
                    "UPDATE resource_versions SET content = 'hacked' WHERE version_num = 1",
                    [],
                )
                .is_err())
        })
        .await
        .unwrap();
    assert!(upd_blocked);

    // 4. Diff between v1 and v3
    let diff = svc.diff_versions("doc:A", 1, 3).await.unwrap();
    assert_eq!(diff.removed_lines, vec!["line2".to_owned()]);
    assert_eq!(diff.added_lines, vec!["line2-milestone".to_owned()]);

    // 5. Batch modifies BOTH doc:A (v4->v5) and doc:B (v1->v2)
    svc.apply_batch(
        "batch-001",
        vec![
            ("doc:A".to_owned(), "batch-A-content".to_owned()),
            ("doc:B".to_owned(), "batch-B-content".to_owned()),
        ],
        "u-alice",
        10_000,
    )
    .await
    .unwrap();

    // Human manually edits doc:B afterward (v2 -> v3)
    svc.save_version("doc:B", "manual-edit-B", "u-bob", None, 11_000)
        .await
        .unwrap();

    // 6. Conditional restore of batch-001:
    //    - doc:A has NO conflict -> restored to v4 content, creating NEW version v6 (is_restore = true)!
    //    - doc:B has conflict (expected v2, current v3) -> preserved as "manual-edit-B" & reported in conflicts!
    let report = svc
        .conditional_restore_batch("batch-001", "u-alice", 12_000)
        .await
        .unwrap();
    assert_eq!(report.restored, vec![("doc:A".to_owned(), 6)]);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.conflicts[0].resource_key, "doc:B");
    assert_eq!(report.conflicts[0].expected_after_version, 2);
    assert_eq!(report.conflicts[0].current_version, 3);
    assert_eq!(report.conflicts[0].current_content, "manual-edit-B");

    let (va, ca) = svc.get_current_content("doc:A").await.unwrap();
    assert_eq!(va, 6);
    assert_eq!(ca, "line1\nline2-after");

    let (vb, cb) = svc.get_current_content("doc:B").await.unwrap();
    assert_eq!(vb, 3);
    assert_eq!(cb, "manual-edit-B");

    // Verify restore itself generated an immutable version row with is_restore = true
    let hist_a_after = svc.list_history("doc:A", 5_000).await.unwrap();
    assert!(hist_a_after.last().unwrap().is_restore);

    let _ = fs::remove_dir_all(&dir);
}
