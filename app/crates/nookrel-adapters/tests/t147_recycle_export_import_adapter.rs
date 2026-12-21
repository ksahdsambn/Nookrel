//! T147 Adapter Integration Tests.
//!
//! Covers archived project authorized export (project_admin and allow_export=1
//! allowed, unauthorized denied), complete portable package with tasks/docs/
//! tables/cross-table relations/workbooks/file originals, explicit excluded
//! categories, explicit missing_items reporting when a blob is missing on disk,
//! zero credentials/secrets/private AI sessions/audit logs in decompressed
//! bundle, tamper detection (ChecksumMismatch), re-import with remapped
//! cross-table relations and intact file SHA-256 starting in
//! pending_permission_confirm before explicit confirm_import_permissions, and
//! unified full-resource recycle bin (30-day retention, 410 expiry, restore
//! intact, permanent purge preserving audit_logs).

use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::{FailPoint, FileStore};
use nookrel_adapters::project_export::{
    ApprovedPermissionMapping, ProjectExportError, ProjectExportService,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::recycle_bin::DEFAULT_RETENTION_MS;
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t147-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_human(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t147', 'T147 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'secret_pw_hash_never_export', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[tokio::test]
async fn t147_archived_export_verify_reimport_permissions_and_full_recycle_bin() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let file_store = FileStore::new(pool.clone(), &dir);
    let exporter = ProjectExportService::new(pool.clone(), file_store.clone(), &dir);

    let now_ms = 1_767_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-147", "root147", "root_admin", now_ms).await;
    let _alice_id = seed_human(&pool, "usr-alice-147", "alice147", "member", now_ms).await;
    let _noexp_id = seed_human(&pool, "usr-noexp-147", "noexp147", "member", now_ms).await;
    let _outsider_id = seed_human(&pool, "usr-out-147", "out147", "member", now_ms).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-147",
            "req-p147",
            CreateProjectInput {
                name: "Archive Export Project".to_owned(),
                description: "Full project with relations and files".to_owned(),
                icon: "archive".to_owned(),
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

    // Add alice (editor + allow_export=1) and noexp (editor + allow_export=0)
    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role, allow_export
                 ) VALUES (?1, 'usr-alice-147', 'human', 'editor', 1)",
                params![pid],
            )?;
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role, allow_export
                 ) VALUES (?1, 'usr-noexp-147', 'human', 'editor', 0)",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("memberships");

    // Create 2 tables with a cross-table relation def & link record!
    let t_vendors = tables
        .create_table(
            &puid,
            "Vendors",
            "",
            Some(vec![CreateFieldInput {
                name: "VendorName".to_owned(),
                field_type: "text".to_owned(),
                description: String::new(),
                is_primary: true,
                is_required: false,
                is_unique: false,
                is_indexed: false,
                default_value: None,
                config: None,
            }]),
            "usr-root-147",
        )
        .await
        .expect("vendors table");
    let t_assets = tables
        .create_table(
            &puid,
            "Assets",
            "",
            Some(vec![
                CreateFieldInput {
                    name: "AssetName".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "VendorLink".to_owned(),
                    field_type: "relation".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({ "target_table_uid": t_vendors.table_uid })),
                },
            ]),
            "usr-root-147",
        )
        .await
        .expect("assets table");

    // Store two real files via FileStore: one intact original, one whose disk blob we will delete to test missing_items!
    let payload_good = b"Nookrel T147 Original Attachment Payload v1";
    let f_good = file_store
        .store_stream_with_failpoint(
            "usr-root-147",
            &puid,
            None,
            "contract.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(payload_good),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store good file");

    let payload_missing = b"Blob that disappears on disk before export";
    let f_missing = file_store
        .store_stream_with_failpoint(
            "usr-root-147",
            &puid,
            None,
            "lost_scan.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(payload_missing),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store missing file");

    // Remove the second file's physical blob from disk so missing_items MUST report it explicitly!
    let missing_rel: String = pool
        .read({
            let b3 = f_missing.blake3_hex.clone();
            move |conn| {
                conn.query_row(
                    "SELECT rel_path FROM file_blobs WHERE blake3_hex = ?1",
                    params![b3],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("missing rel");
    let missing_disk_path = file_store.blobs_dir().join(&missing_rel);
    if let Ok(meta) = fs::metadata(&missing_disk_path) {
        let mut perms = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(&missing_disk_path, perms);
    }
    fs::remove_file(&missing_disk_path).expect("remove blob to test missing_items");

    // Seed task (version 3), comment, doc+block, workbook+sheet, relation def + link, file attachment,
    // PLUS forbidden secrets/sessions/webhooks/audit that MUST NEVER enter the export package!
    let vendor_fuid = t_vendors.fields[0].field_uid.clone();
    let asset_name_fuid = t_assets.fields[0].field_uid.clone();
    let rel_fuid = t_assets.fields[1].field_uid.clone();
    pool.write({
        let pid = proj.id;
        let puid_c = puid.clone();
        let vtuid = t_vendors.table_uid.clone();
        let atuid = t_assets.table_uid.clone();
        let rfuid = rel_fuid.clone();
        let good_fuid = f_good.file_uid.clone();
        let good_vuid = f_good.version_uid.clone();
        move |conn| {
            let v_tid: i64 = conn.query_row(
                "SELECT id FROM tbl_tables WHERE table_uid = ?1",
                params![vtuid],
                |r| r.get(0),
            )?;
            let a_tid: i64 = conn.query_row(
                "SELECT id FROM tbl_tables WHERE table_uid = ?1",
                params![atuid],
                |r| r.get(0),
            )?;
            let rel_fid: i64 = conn.query_row(
                "SELECT id FROM tbl_fields WHERE field_uid = ?1",
                params![rfuid],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO tbl_records (record_uid, table_id, version, position, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('rec_v1', ?1, 2, 0, ?2, 'usr-root-147', 'usr-root-147', ?3, ?3)",
                params![v_tid, json!({ &vendor_fuid: "Acme Corp" }).to_string(), now_ms],
            )?;
            let v_rid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_records (record_uid, table_id, version, position, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('rec_a1', ?1, 4, 0, ?2, 'usr-root-147', 'usr-root-147', ?3, ?3)",
                params![a_tid, json!({ &asset_name_fuid: "Server-01", &rfuid: ["rec_v1"] }).to_string(), now_ms],
            )?;
            let a_rid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_relation_defs (
                    relation_field_id, relation_field_uid, project_id, source_table_id, target_table_id,
                    cardinality, is_bidirectional, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 'many_to_one', 0, ?6, ?6)",
                params![rel_fid, rfuid, pid, a_tid, v_tid, now_ms],
            )?;
            conn.execute(
                "INSERT INTO tbl_relation_links (
                    project_id, relation_field_id, relation_field_uid,
                    source_table_id, source_record_id, source_record_uid,
                    target_table_id, target_record_id, target_record_uid,
                    stale_flag, stale_reason, position, created_by_uid, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 'rec_a1', ?6, ?7, 'rec_v1', 0, '', 0, 'usr-root-147', ?8, ?8)",
                params![pid, rel_fid, rfuid, a_tid, a_rid, v_tid, v_rid, now_ms],
            )?;
            conn.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, status, priority,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                 ) VALUES ('tsk_147_1', ?1, 'Review Contract', 'Body', 'in_progress', 'high',
                           'usr-root-147', 'usr-root-147', ?2, ?2, 3)",
                params![pid, now_ms],
            )?;
            conn.execute(
                "INSERT INTO file_references (
                    project_id, file_uid, file_version_uid, target_type, target_uid,
                    created_by_uid, created_at_ms
                 ) VALUES (?1, ?2, ?3, 'task', 'tsk_147_1', 'usr-root-147', ?4)",
                params![pid, good_fuid, good_vuid, now_ms],
            )?;
            conn.execute(
                "INSERT INTO doc_documents (
                    doc_uid, project_id, title, current_version, plain_text, block_order_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                 ) VALUES ('doc_147_1', ?1, 'Runbook', 2, 'Hello', '[\"blk_1\"]',
                           'usr-root-147', 'usr-root-147', ?2, ?2)",
                params![pid, now_ms],
            )?;
            let did = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO doc_blocks (
                    doc_id, block_uid, block_type, attrs_json, content_json, plain_text,
                    position, content_hash, created_version, updated_version
                 ) VALUES (?1, 'blk_1', 'paragraph', '{}', '[{\"type\":\"text\",\"text\":\"Hello\"}]',
                           'Hello', 0, 'h1', 1, 1)",
                params![did],
            )?;
            conn.execute(
                "INSERT INTO wb_workbooks (
                    workbook_uid, project_id, name, date_system, current_version, active_sheet_uid,
                    metadata_json, created_by_uid, created_at_ms, updated_by_uid, updated_at_ms
                 ) VALUES ('wb_147_1', ?1, 'Budget', '1900', 1, 'sh_1', '{}', 'usr-root-147', ?2, 'usr-root-147', ?2)",
                params![pid, now_ms],
            )?;
            let wbid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO wb_sheets (
                    sheet_uid, workbook_id, name, position, hidden, frozen_rows, frozen_cols,
                    grid_meta_json, created_at_ms, updated_at_ms
                 ) VALUES ('sh_1', ?1, 'Sheet1', 0, 0, 0, 0, '{}', ?2, ?2)",
                params![wbid, now_ms],
            )?;
            // Seed private AI session & webhook secret -> MUST NEVER leak into export!
            conn.execute(
                "INSERT INTO ai_sessions (
                    session_uid, owner_uid, project_uid, title, status, created_at_ms, updated_at_ms
                 ) VALUES ('ais_secret_147', 'usr-alice-147', ?1, 'SUPER_PRIVATE_CHAT_TOKEN', 'active', ?2, ?2)",
                params![puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO webhook_subscriptions (
                    webhook_uid, project_uid, name, target_url, allow_approved_private,
                    subscribed_events_json, signing_secret_uid, secret_fingerprint, secret_prefix,
                    enabled, created_by_uid, created_at_ms, updated_at_ms
                 ) VALUES ('whk_secret_147', ?1, 'SecretHook', 'https://hooks.example.com/x', 0,
                           '[\"*\"]', 'WHSEC_NEVER_EXPORT_999', 'fp', 'whsec_', 1, 'usr-root-147', ?2, ?2)",
                params![puid_c, now_ms],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed rich project");

    // 1. Archive project -> verify authorized export SUCCEEDS (alice with allow_export=1),
    //    while noexp (allow_export=0) gets Forbidden & outsider gets NotFound!
    projects
        .archive_project(
            root_id,
            "usr-root-147",
            "req-arch-147",
            &puid,
            now_ms + 1_000,
        )
        .await
        .expect("archive");

    let denied_noexp = exporter
        .export_project("usr-noexp-147", &puid, "req-exp-no", now_ms + 2_000)
        .await
        .expect_err("noexp must be denied");
    assert!(matches!(denied_noexp, ProjectExportError::Forbidden(_)));

    let denied_out = exporter
        .export_project("usr-out-147", &puid, "req-exp-out", now_ms + 2_000)
        .await
        .expect_err("outsider must get not found");
    assert!(matches!(denied_out, ProjectExportError::NotFound(_)));

    let meta = exporter
        .export_project("usr-alice-147", &puid, "req-exp-ok", now_ms + 3_000)
        .await
        .expect("archived authorized export");
    assert_eq!(meta.object_counts.tasks, 1);
    assert_eq!(meta.object_counts.documents, 1);
    assert_eq!(meta.object_counts.tables, 2);
    assert_eq!(meta.object_counts.relation_defs, 1);
    assert_eq!(meta.object_counts.relation_links, 1);
    assert_eq!(meta.object_counts.workbooks, 1);
    assert_eq!(meta.object_counts.files, 2);
    assert_eq!(meta.missing_items.len(), 1);
    assert_eq!(meta.missing_items[0].resource_uid, f_missing.file_uid);
    assert!(meta.excluded_categories.iter().any(|c| c == "credentials"));
    assert!(
        meta.excluded_categories
            .iter()
            .any(|c| c == "private_ai_sessions")
    );

    // Inspect raw decompressed package -> ZERO secrets/private sessions/password hashes!
    let (_m2, pkg_bytes) = exporter
        .load_export_package_bytes("usr-root-147", Some(&puid), &meta.export_uid)
        .await
        .expect("load bytes");
    let raw_decompressed = zstd::decode_all(Cursor::new(&pkg_bytes)).expect("decode zstd");
    let raw_text = String::from_utf8(raw_decompressed).expect("utf8");
    assert!(!raw_text.contains("SUPER_PRIVATE_CHAT_TOKEN"));
    assert!(!raw_text.contains("WHSEC_NEVER_EXPORT_999"));
    assert!(!raw_text.contains("secret_pw_hash_never_export"));

    // 2. Verify authentic package passes; tampered package MUST fail with ChecksumMismatch!
    let report = exporter
        .verify_package_bytes(&pkg_bytes)
        .expect("verify ok");
    assert!(report.ok);
    assert_eq!(report.missing_items.len(), 1);

    let mut tampered = pkg_bytes.clone();
    if let Some(last) = tampered.last_mut() {
        *last ^= 0xff;
    }
    let tamper_err = exporter
        .import_project_package(
            "usr-root-147",
            &tampered,
            None,
            "req-tamper",
            now_ms + 4_000,
        )
        .await
        .expect_err("tampered must fail");
    assert!(matches!(
        tamper_err,
        ProjectExportError::ChecksumMismatch(_)
    ));

    // 3. Re-import package -> intact file SHA-256 + remapped cross-table relations +
    //    pending_permission_confirm (alice does NOT have access until confirmed!)
    let batch = exporter
        .import_project_package(
            "usr-root-147",
            &pkg_bytes,
            Some("Reimported T147 Project"),
            "req-imp-147",
            now_ms + 5_000,
        )
        .await
        .expect("import ok");
    assert_eq!(batch.status, "pending_permission_confirm");
    assert_eq!(batch.counts.tasks, 1);
    assert_eq!(batch.counts.relation_defs, 1);
    assert_eq!(batch.counts.relation_links, 1);
    assert_eq!(batch.counts.files, 1);
    assert_eq!(batch.counts.file_references, 1);

    // Before confirmation: alice is NOT a member of the reimported project!
    let alice_has_before: i64 = pool
        .read({
            let tp = batch.target_project_uid.clone();
            move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM project_memberships pm
                     JOIN projects p ON p.id = pm.project_id
                     WHERE p.project_uid = ?1 AND pm.subject_uid = 'usr-alice-147'",
                    params![tp],
                    |r| r.get(0),
                )
                .map_err(Into::into)
            }
        })
        .await
        .expect("check alice before");
    assert_eq!(alice_has_before, 0);

    // Confirm permission mappings -> status becomes completed and alice gains editor access!
    let confirmed = exporter
        .confirm_import_permissions(
            "usr-root-147",
            &batch.import_uid,
            vec![ApprovedPermissionMapping {
                user_uid: "usr-alice-147".to_owned(),
                role: "editor".to_owned(),
                allow_export: true,
            }],
            "req-conf-147",
            now_ms + 6_000,
        )
        .await
        .expect("confirm permissions");
    assert_eq!(confirmed.status, "completed");

    let (alice_after, rel_links_after, file_sha_after): (i64, i64, String) = pool
        .read({
            let tp = batch.target_project_uid.clone();
            move |conn| {
                let a: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM project_memberships pm
                     JOIN projects p ON p.id = pm.project_id
                     WHERE p.project_uid = ?1 AND pm.subject_uid = 'usr-alice-147' AND pm.role = 'editor'",
                    params![tp],
                    |r| r.get(0),
                )?;
                let rl: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM tbl_relation_links rl
                     JOIN projects p ON p.id = rl.project_id
                     WHERE p.project_uid = ?1",
                    params![tp],
                    |r| r.get(0),
                )?;
                let sha: String = conn.query_row(
                    "SELECT fv.sha256_hex FROM file_versions fv
                     JOIN files f ON f.id = fv.file_id
                     JOIN projects p ON p.id = f.project_id
                     WHERE p.project_uid = ?1 LIMIT 1",
                    params![tp],
                    |r| r.get(0),
                )?;
                Ok((a, rl, sha))
            }
        })
        .await
        .expect("verify restored state");
    assert_eq!(alice_after, 1);
    assert_eq!(rel_links_after, 1);
    assert_eq!(file_sha_after, f_good.sha256_hex);

    // 4. Unified Full-Resource Recycle Bin: soft-delete project + task -> list -> expired -> restore -> purge preserving audit_logs!
    let del_ts = now_ms + 10_000;
    pool.write({
        let tp = batch.target_project_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE projects SET deleted_at_ms = ?1, status = 'deleted' WHERE project_uid = ?2",
                params![del_ts, tp],
            )?;
            conn.execute(
                "UPDATE tasks SET deleted_at_ms = ?1 WHERE task_uid = 'tsk_147_1'",
                params![del_ts],
            )?;
            Ok(())
        }
    })
    .await
    .expect("soft delete");

    let bin_items = exporter
        .list_recycle_bin("usr-root-147", None, None, del_ts + 1_000)
        .await
        .expect("list recycle bin");
    assert!(bin_items.iter().any(|i| i.resource_type == "project"
        && i.resource_uid == batch.target_project_uid
        && !i.expired));
    assert!(
        bin_items
            .iter()
            .any(|i| i.resource_type == "task" && i.resource_uid == "tsk_147_1" && !i.expired)
    );

    // Past 30-day retention window -> RecycleBinExpired (410)!
    let exp_err = exporter
        .restore_recycle_item(
            "usr-root-147",
            "project",
            &batch.target_project_uid,
            "req-exp-res",
            del_ts + DEFAULT_RETENTION_MS + 1,
        )
        .await
        .expect_err("expired restore must fail");
    assert!(matches!(exp_err, ProjectExportError::RecycleBinExpired));

    // Within 30-day window -> restores intact (with relations & attachments)!
    let _ = exporter
        .restore_recycle_item(
            "usr-root-147",
            "project",
            &batch.target_project_uid,
            "req-res-ok",
            del_ts + 5_000,
        )
        .await
        .expect("restore project");
    let _ = exporter
        .restore_recycle_item(
            "usr-root-147",
            "task",
            "tsk_147_1",
            "req-res-task",
            del_ts + 5_000,
        )
        .await
        .expect("restore task");

    // Soft-delete again & permanently purge project -> project gone while audit_logs strictly preserved!
    pool.write({
        let tp = batch.target_project_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE projects SET deleted_at_ms = ?1, status = 'deleted' WHERE project_uid = ?2",
                params![del_ts + 10_000, tp],
            )?;
            Ok(())
        }
    })
    .await
    .expect("re-delete");

    let audit_before: i64 = pool
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .expect("audit before");

    let _ = exporter
        .purge_recycle_item(
            "usr-root-147",
            "project",
            &batch.target_project_uid,
            &batch.target_project_uid,
            "req-purge-147",
            del_ts + 11_000,
        )
        .await
        .expect("purge project");

    let (proj_left, audit_after): (i64, i64) = pool
        .read({
            let tp = batch.target_project_uid.clone();
            move |conn| {
                let p: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM projects WHERE project_uid = ?1",
                    params![tp],
                    |r| r.get(0),
                )?;
                let a: i64 = conn.query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))?;
                Ok((p, a))
            }
        })
        .await
        .expect("verify purge");
    assert_eq!(proj_left, 0);
    assert!(audit_after > audit_before);

    let _ = fs::remove_dir_all(&dir);
}
