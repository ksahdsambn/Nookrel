//! T160 Attempt 3 Regression Tests:
//! Verifies canonical document version history (`doc_deltas` + `doc_snapshots` ->
//! `list_versions` / `replay_version` / `diff_versions` / `restore_version`),
//! single-writer document edit leases on `ExternalOpsService::local_edit_doc_blocks`,
//! and `tbl_typed_indexes` synchronization across all 4 owned adapters:
//! 1. `external_ops` (`create_doc` + `local_edit_doc_blocks` + active human lease `409`)
//! 2. `project_export` (export -> import doc history + `tbl_typed_indexes`)
//! 3. `tower_migration` (initial doc + `overwrite_by_source` v2 doc history + table import)
//! 4. `automations` (`generate_report` doc history + `run_autofill` `tbl_typed_indexes` sync)

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::automations::{
    AutomationService, CreateAutomationRuleInput, ExecuteTargetInput, ScheduleSpec,
};
use nookrel_adapters::credentials::{CredentialService, MasterKeyRing, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::{DocBlockInput, DocumentService};
use nookrel_adapters::external_ops::{
    ExtCreateDocInput, ExtDocBlockEditOp, ExtDocBlockInput, ExtDocLocalEditInput, ExternalOpsError,
    ExternalOpsService,
};
use nookrel_adapters::file_store::FileStore;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::project_export::ProjectExportService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use nookrel_adapters::tower_migration::{
    TowerCommitInput, TowerDryRunInput, TowerExportBundle, TowerMigrationService, TowerSourceDoc,
    TowerSourceProject, TowerSourceTable,
};
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t160-consistency-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_root_human(pool: &Arc<DbPool>, user_uid: &str, username: &str, now_ms: i64) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t160', 'T160 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'en', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, 'root_admin', 1, ?2)",
            params![id, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed root human")
}

#[tokio::test]
async fn t160_external_ops_doc_history_and_single_writer_lease() {
    let dir = temp_dir("ext-ops");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let docs = DocumentService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());

    let now = 1_769_000_000_000i64;
    let owner_id = seed_root_human(&pool, "usr-root-ext", "rootext", now).await;

    let proj = projects
        .create_blank_project(
            owner_id,
            "usr-root-ext",
            "req-proj-ext",
            CreateProjectInput {
                name: "Ext Doc Consistency".to_owned(),
                description: String::new(),
                icon: "file-text".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");

    let agent = agents
        .create_agent(owner_id, "DocBot", "Doc writer bot", now)
        .await
        .expect("create agent");
    agents
        .set_api_channels(agent.id, true, false, now)
        .await
        .expect("enable rest");

    let pid = proj.id;
    let puid = proj.project_uid.clone();
    let auid = agent.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout, granted_actions
             ) VALUES (?1, ?2, 'agent', 'editor', 0, 0, 0, 'docs')",
            params![pid, &auid],
        )?;
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json, scope_json,
                max_per_run, max_cumulative, window_secs, allow_auto_complete,
                status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                'pre-t160-ext', ?1, ?2, ?3, 'agent',
                '[\"rest\"]', '[\"doc.create\",\"doc.local_edit\"]', '{}',
                20, 100, 86400, 0, 'active', 'usr-root-ext', ?4, ?5, ?5
             )",
            params![pid, &puid, &auid, now + 86_400_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("grant membership and preauth");

    let tok = creds
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue token");
    let caller = ext
        .verify_rest_caller(&tok.raw_token_once, Some("en"), "req-auth-ext", Some(now))
        .await
        .expect("verify caller");

    // 1. Agent creates doc v1 -> MUST record canonical doc_deltas + base v1 doc_snapshots!
    let created = ext
        .create_doc(
            &caller,
            "req-ext-create-doc",
            &proj.project_uid,
            ExtCreateDocInput {
                title: "Agent Runbook".to_owned(),
                blocks: vec![
                    ExtDocBlockInput {
                        block_uid: Some("blk-1".to_owned()),
                        block_type: Some("heading".to_owned()),
                        attrs: Some(json!({"level": 1})),
                        plain_text: "Header v1".to_owned(),
                        ..ExtDocBlockInput::default()
                    },
                    ExtDocBlockInput {
                        block_uid: Some("blk-2".to_owned()),
                        block_type: Some("paragraph".to_owned()),
                        attrs: Some(json!({})),
                        plain_text: "Body v1".to_owned(),
                        ..ExtDocBlockInput::default()
                    },
                    ExtDocBlockInput {
                        block_uid: Some("blk-3".to_owned()),
                        block_type: Some("paragraph".to_owned()),
                        attrs: Some(json!({})),
                        plain_text: "Removable note".to_owned(),
                        ..ExtDocBlockInput::default()
                    },
                ],
                approval_uid: None,
                preauth_uid: Some("pre-t160-ext".to_owned()),
            },
            Some(now + 10),
        )
        .await
        .expect("ext create doc");
    assert_eq!(created.current_version, 1);

    let v1_list = docs
        .list_versions(&created.doc_uid, owner_id)
        .await
        .expect("list v1");
    assert_eq!(v1_list.len(), 1);
    let v1_replay = docs
        .replay_version(&created.doc_uid, owner_id, 1)
        .await
        .expect("replay v1");
    assert_eq!(v1_replay.title, "Agent Runbook");
    assert_eq!(v1_replay.blocks.len(), 3);

    // 2. Human acquires single-writer lease -> Agent local_edit MUST fail with 409 Conflict!
    let human_lease = docs
        .acquire_doc_lease(
            &created.doc_uid,
            owner_id,
            "usr-root-ext",
            "human",
            60_000,
            now + 20,
        )
        .await
        .expect("acquire human lease");

    let edit_ops = vec![
        ExtDocBlockEditOp {
            op: "update".to_owned(),
            block_uid: "blk-2".to_owned(),
            plain_text: Some("Body v2 updated".to_owned()),
            ..ExtDocBlockEditOp::default()
        },
        ExtDocBlockEditOp {
            op: "insert_after".to_owned(),
            block_uid: "blk-2".to_owned(),
            new_block_uid: Some("blk-new".to_owned()),
            block_type: Some("paragraph".to_owned()),
            plain_text: Some("Added section v2".to_owned()),
            ..ExtDocBlockEditOp::default()
        },
        ExtDocBlockEditOp {
            op: "delete".to_owned(),
            block_uid: "blk-3".to_owned(),
            ..ExtDocBlockEditOp::default()
        },
    ];

    let locked_err = ext
        .local_edit_doc_blocks(
            &caller,
            "req-ext-locked",
            &proj.project_uid,
            &created.doc_uid,
            ExtDocLocalEditInput {
                expected_version: 1,
                ops: edit_ops.clone(),
                approval_uid: None,
                preauth_uid: Some("pre-t160-ext".to_owned()),
            },
            Some(now + 30),
        )
        .await
        .expect_err("active human lease must block external agent local_edit");
    assert!(
        matches!(locked_err, ExternalOpsError::Conflict(_)),
        "expected Conflict while human holds lease, got {locked_err:?}"
    );

    // Verify zero writes happened while locked
    let still_v1 = docs
        .get_document(&created.doc_uid, owner_id, now + 35)
        .await
        .expect("doc after blocked edit");
    assert_eq!(still_v1.current_version, 1);

    // 3. Human releases lease -> Agent local_edit succeeds and writes canonical DeltaOp!
    docs.release_doc_lease(&created.doc_uid, &human_lease.lease_token)
        .await
        .expect("release lease");

    let edited = ext
        .local_edit_doc_blocks(
            &caller,
            "req-ext-edit-ok",
            &proj.project_uid,
            &created.doc_uid,
            ExtDocLocalEditInput {
                expected_version: 1,
                ops: edit_ops,
                approval_uid: None,
                preauth_uid: Some("pre-t160-ext".to_owned()),
            },
            Some(now + 40),
        )
        .await
        .expect("local edit after lease release");
    assert_eq!(edited.current_version, 2);

    // 4. DocumentService list_versions / diff_versions(1, 2) / restore_version(1) MUST succeed!
    let versions = docs
        .list_versions(&created.doc_uid, owner_id)
        .await
        .expect("list versions");
    assert_eq!(versions.len(), 2);

    let diff = docs
        .diff_versions(&created.doc_uid, owner_id, 1, 2)
        .await
        .expect("diff v1->v2 must parse canonical DeltaOp without 500");
    assert!(
        diff.items
            .iter()
            .any(|i| i.block_uid == "blk-2" && i.change == "modified"),
        "expected blk-2 modified in {diff:?}"
    );
    assert!(
        diff.items
            .iter()
            .any(|i| i.block_uid == "blk-new" && i.change == "added"),
        "expected blk-new added in {diff:?}"
    );
    assert!(
        diff.items
            .iter()
            .any(|i| i.block_uid == "blk-3" && i.change == "removed"),
        "expected blk-3 removed in {diff:?}"
    );
    assert!(
        !diff.items.iter().any(|i| i.block_uid == "blk-1"),
        "untouched blk-1 must not appear in diff: {diff:?}"
    );

    let restore_lease = docs
        .acquire_doc_lease(
            &created.doc_uid,
            owner_id,
            "usr-root-ext",
            "human",
            60_000,
            now + 50,
        )
        .await
        .expect("lease for restore");
    let restored = docs
        .restore_version(
            &created.doc_uid,
            owner_id,
            "usr-root-ext",
            &restore_lease.lease_token,
            2,
            1,
            now + 60,
        )
        .await
        .expect("restore v1");
    assert_eq!(restored.version_no, 3);
    let after_restore = docs
        .get_document(&created.doc_uid, owner_id, now + 65)
        .await
        .expect("doc after restore");
    assert_eq!(after_restore.blocks.len(), 3);
    assert_eq!(after_restore.blocks[1].plain_text, "Body v1");
    assert_eq!(after_restore.blocks[2].plain_text, "Removable note");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t160_project_export_import_doc_history_and_typed_indexes() {
    let dir = temp_dir("proj-exp");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let docs = DocumentService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let file_store = FileStore::new(pool.clone(), &dir);
    let exporter = ProjectExportService::new(pool.clone(), file_store, &dir);

    let now = 1_769_100_000_000i64;
    let root_id = seed_root_human(&pool, "usr-root-exp", "rootexp", now).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-exp",
            "req-proj-exp",
            CreateProjectInput {
                name: "Export Source".to_owned(),
                description: String::new(),
                icon: "archive".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");

    // Create doc v1 -> save v2 via DocumentService (has v1 snapshot + v2 delta)
    let doc_v1 = docs
        .create_document(
            &proj.project_uid,
            root_id,
            "usr-root-exp",
            "Migration Spec",
            vec![
                DocBlockInput {
                    block_uid: Some("blk-keep".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!([{"type": "text", "text": "Unchanged intro"}]),
                },
                DocBlockInput {
                    block_uid: Some("blk-edit".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!([{"type": "text", "text": "Draft v1 text"}]),
                },
            ],
            now + 10,
        )
        .await
        .expect("create doc v1");
    let lease = docs
        .acquire_doc_lease(
            &doc_v1.doc_uid,
            root_id,
            "usr-root-exp",
            "human",
            60_000,
            now + 20,
        )
        .await
        .expect("acquire lease");
    let saved_v2 = docs
        .save_document(
            &doc_v1.doc_uid,
            root_id,
            "usr-root-exp",
            &lease.lease_token,
            1,
            Some("Migration Spec v2".to_owned()),
            vec![
                DocBlockInput {
                    block_uid: Some("blk-keep".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!([{"type": "text", "text": "Unchanged intro"}]),
                },
                DocBlockInput {
                    block_uid: Some("blk-edit".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!([{"type": "text", "text": "Finalized v2 text"}]),
                },
            ],
            "manual",
            None,
            now + 30,
        )
        .await
        .expect("save doc v2");
    assert_eq!(saved_v2.version_no, 2);

    // Create table with indexed + unique fields and insert 2 records
    let tbl = tables
        .create_table(
            &proj.project_uid,
            "Assets",
            "",
            Some(vec![
                CreateFieldInput {
                    name: "Code".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: true,
                    is_unique: false,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Serial".to_owned(),
                    field_type: "integer".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: true,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-root-exp",
        )
        .await
        .expect("create table");
    let code_fuid = tbl.fields[0].field_uid.clone();
    let serial_fuid = tbl.fields[1].field_uid.clone();

    for (code, serial) in [("AST-001", 101), ("AST-002", 102)] {
        let mut vals = Map::new();
        vals.insert(code_fuid.clone(), Value::String(code.to_owned()));
        vals.insert(serial_fuid.clone(), json!(serial));
        tables
            .create_record(
                &proj.project_uid,
                &tbl.table_uid,
                vals,
                None,
                "usr-root-exp",
            )
            .await
            .expect("create record");
    }

    // Export and re-import into a new project
    let meta = exporter
        .export_project("usr-root-exp", &proj.project_uid, "req-exp-160", now + 40)
        .await
        .expect("export project");
    let (_, pkg_bytes) = exporter
        .load_export_package_bytes("usr-root-exp", Some(&proj.project_uid), &meta.export_uid)
        .await
        .expect("load package bytes");
    let imported = exporter
        .import_project_package(
            "usr-root-exp",
            &pkg_bytes,
            Some("Imported Consistency Target"),
            "req-imp-160",
            now + 50,
        )
        .await
        .expect("import project");

    // Verify imported doc supports list_versions, replay(1), replay(2), diff(1,2), and restore(1)
    let imp_docs = docs
        .list_documents(&imported.target_project_uid, root_id)
        .await
        .expect("list imported docs");
    assert_eq!(imp_docs.len(), 1);
    let imp_duid = imp_docs[0].doc_uid.clone();

    let versions = docs
        .list_versions(&imp_duid, root_id)
        .await
        .expect("imported doc versions");
    assert!(
        versions.iter().any(|v| v.version_no == 1) && versions.iter().any(|v| v.version_no == 2),
        "expected versions 1 and 2 on imported doc, got {versions:?}"
    );
    let r1 = docs
        .replay_version(&imp_duid, root_id, 1)
        .await
        .expect("replay imported v1");
    let r2 = docs
        .replay_version(&imp_duid, root_id, 2)
        .await
        .expect("replay imported v2");
    assert!(r1.plain_text.contains("Draft v1 text"));
    assert!(r2.plain_text.contains("Finalized v2 text"));

    let diff = docs
        .diff_versions(&imp_duid, root_id, 1, 2)
        .await
        .expect("diff imported v1->v2");
    assert!(diff.title_changed);
    assert_eq!(
        diff.items.len(),
        1,
        "remapped block_uid should produce exactly 1 modified item, got {diff:?}"
    );
    assert_eq!(diff.items[0].change, "modified");

    let imp_lease = docs
        .acquire_doc_lease(
            &imp_duid,
            root_id,
            "usr-root-exp",
            "human",
            60_000,
            now + 60,
        )
        .await
        .expect("lease imported doc");
    let restored = docs
        .restore_version(
            &imp_duid,
            root_id,
            "usr-root-exp",
            &imp_lease.lease_token,
            2,
            1,
            now + 70,
        )
        .await
        .expect("restore imported doc to v1");
    assert_eq!(restored.version_no, 3);

    // Verify imported table synced tbl_typed_indexes for ALL indexed/unique columns!
    let (idx_text_count, idx_num_count): (i64, i64) = pool
        .read({
            let tp = imported.target_project_uid.clone();
            move |conn| {
                let text_cnt: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM tbl_typed_indexes ti
                     JOIN tbl_tables t ON t.id = ti.table_id
                     JOIN projects p ON p.id = t.project_id
                     WHERE p.project_uid = ?1 AND ti.text_val IN ('AST-001', 'AST-002')",
                    params![tp],
                    |r| r.get(0),
                )?;
                let num_cnt: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM tbl_typed_indexes ti
                     JOIN tbl_tables t ON t.id = ti.table_id
                     JOIN projects p ON p.id = t.project_id
                     WHERE p.project_uid = ?1 AND ti.int_val IN (101, 102) AND ti.unique_key IS NOT NULL",
                    params![tp],
                    |r| r.get(0),
                )?;
                Ok((text_cnt, num_cnt))
            }
        })
        .await
        .expect("check imported typed indexes");
    assert_eq!(idx_text_count, 2);
    assert_eq!(idx_num_count, 2);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t160_tower_migration_doc_history_overwrite_and_table_indexes() {
    let dir = temp_dir("tower-mig");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let creds = CredentialService::new(pool.clone());
    let ring = MasterKeyRing::new(1, [0x22u8; 32]);
    let file_store = FileStore::new(pool.clone(), &dir);
    let tower = TowerMigrationService::new(pool.clone(), creds, ring, file_store);
    let docs = DocumentService::new(pool.clone());

    let now = 1_769_200_000_000i64;
    let root_id = seed_root_human(&pool, "usr-root-tw", "roottw", now).await;

    let mut row1 = HashMap::new();
    row1.insert("Key".to_owned(), "TW-1".to_owned());
    let bundle_v1 = TowerExportBundle {
        projects: vec![TowerSourceProject {
            source_id: "tw-prj-1".to_owned(),
            name: "Tower Migrated".to_owned(),
            description: "Migrated workspace".to_owned(),
            author_source_id: "tw-u1".to_owned(),
            created_at_ms: now,
        }],
        docs: vec![TowerSourceDoc {
            source_id: "tw-doc-1".to_owned(),
            project_source_id: "tw-prj-1".to_owned(),
            title: "Tower Spec v1".to_owned(),
            content: "Initial Tower doc body".to_owned(),
            author_source_id: "tw-u1".to_owned(),
            created_at_ms: now,
        }],
        tables: vec![TowerSourceTable {
            source_id: "tw-tbl-1".to_owned(),
            project_source_id: "tw-prj-1".to_owned(),
            name: "Tower Sheet".to_owned(),
            columns: vec!["Key".to_owned()],
            rows: vec![row1],
            author_source_id: "tw-u1".to_owned(),
            created_at_ms: now,
        }],
        ..TowerExportBundle::default()
    };

    let inv1 = tower
        .inventory_from_local_bundle("usr-root-tw", bundle_v1)
        .await
        .expect("inventory v1");
    let dry1 = tower
        .dry_run_batch(
            "usr-root-tw",
            &inv1.batch_uid,
            TowerDryRunInput {
                selected_project_source_ids: vec!["tw-prj-1".to_owned()],
                member_mappings: HashMap::new(),
                conflict_strategy: "skip".to_owned(),
            },
        )
        .await
        .expect("dry run v1");
    let rep1 = tower
        .commit_batch(
            "usr-root-tw",
            &inv1.batch_uid,
            TowerCommitInput {
                confirmed_dry_run_hash: dry1.dry_run_hash,
                locale: Some("en".to_owned()),
                fail_after_items: None,
            },
        )
        .await
        .expect("commit v1");
    assert_eq!(rep1.status, "completed");

    let doc_uid: String = pool
        .read(|conn| {
            conn.query_row(
                "SELECT target_uid FROM tower_migration_items
                 WHERE source_type = 'doc' AND source_id = 'tw-doc-1'",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("migrated doc_uid");

    // v1 must already be replayable & listed!
    let v1_list = docs
        .list_versions(&doc_uid, root_id)
        .await
        .expect("list migrated v1");
    assert_eq!(v1_list.len(), 1);
    let r1 = docs
        .replay_version(&doc_uid, root_id, 1)
        .await
        .expect("replay migrated v1");
    assert_eq!(r1.title, "Tower Spec v1");
    assert_eq!(r1.plain_text, "Initial Tower doc body");

    // Second batch overwrites the doc via overwrite_by_source -> v2!
    let bundle_v2 = TowerExportBundle {
        projects: vec![TowerSourceProject {
            source_id: "tw-prj-1".to_owned(),
            name: "Tower Migrated".to_owned(),
            description: "Migrated workspace".to_owned(),
            author_source_id: "tw-u1".to_owned(),
            created_at_ms: now + 1_000,
        }],
        docs: vec![TowerSourceDoc {
            source_id: "tw-doc-1".to_owned(),
            project_source_id: "tw-prj-1".to_owned(),
            title: "Tower Spec v2".to_owned(),
            content: "Updated Tower doc body v2".to_owned(),
            author_source_id: "tw-u1".to_owned(),
            created_at_ms: now + 1_000,
        }],
        ..TowerExportBundle::default()
    };
    let inv2 = tower
        .inventory_from_local_bundle("usr-root-tw", bundle_v2)
        .await
        .expect("inventory v2");
    let dry2 = tower
        .dry_run_batch(
            "usr-root-tw",
            &inv2.batch_uid,
            TowerDryRunInput {
                selected_project_source_ids: vec!["tw-prj-1".to_owned()],
                member_mappings: HashMap::new(),
                conflict_strategy: "overwrite_by_source".to_owned(),
            },
        )
        .await
        .expect("dry run v2");
    let rep2 = tower
        .commit_batch(
            "usr-root-tw",
            &inv2.batch_uid,
            TowerCommitInput {
                confirmed_dry_run_hash: dry2.dry_run_hash,
                locale: Some("en".to_owned()),
                fail_after_items: None,
            },
        )
        .await
        .expect("commit v2");
    assert_eq!(rep2.status, "completed");

    let versions = docs
        .list_versions(&doc_uid, root_id)
        .await
        .expect("list versions after overwrite");
    assert_eq!(versions.len(), 2);
    let diff = docs
        .diff_versions(&doc_uid, root_id, 1, 2)
        .await
        .expect("diff migrated v1->v2");
    assert!(diff.title_changed);
    assert!(diff.items.iter().any(|i| i.change == "modified"));

    let lease = docs
        .acquire_doc_lease(
            &doc_uid,
            root_id,
            "usr-root-tw",
            "human",
            60_000,
            now + 2_000,
        )
        .await
        .expect("lease migrated doc");
    let restored = docs
        .restore_version(
            &doc_uid,
            root_id,
            "usr-root-tw",
            &lease.lease_token,
            2,
            1,
            now + 2_100,
        )
        .await
        .expect("restore migrated v1");
    assert_eq!(restored.version_no, 3);
    let after = docs
        .get_document(&doc_uid, root_id, now + 2_200)
        .await
        .expect("doc after restore");
    assert_eq!(after.title, "Tower Spec v1");
    assert_eq!(after.plain_text, "Initial Tower doc body");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t160_automations_generate_report_history_and_run_autofill_typed_index() {
    let dir = temp_dir("auto-cons");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let docs = DocumentService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let automations = AutomationService::new(pool.clone());

    let now = 1_769_300_000_000i64;
    let root_id = seed_root_human(&pool, "usr-root-auto", "rootauto", now).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-auto",
            "req-proj-auto",
            CreateProjectInput {
                name: "Automation Consistency".to_owned(),
                description: String::new(),
                icon: "zap".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");

    // Seed pre-authorization allowing generate_report & run_autofill
    let pid = proj.id;
    let puid = proj.project_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO ai_pre_authorizations (
                preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                allowed_channels_json, allowed_actions_json, scope_json,
                max_per_run, max_cumulative, window_secs, allow_auto_complete,
                status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                'pre-t160-auto', ?1, ?2, 'usr-root-auto', 'human',
                '[\"builtin_ai\"]', '[\"generate_report\",\"run_autofill\"]', '{}',
                20, 100, 86400, 0, 'active', 'usr-root-auto', ?3, ?4, ?4
             )",
            params![pid, &puid, now + 86_400_000, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed automation preauth");

    // 1. generate_report -> doc MUST have canonical v1 delta + snapshot!
    let report_rule = automations
        .create_rule(
            "usr-root-auto",
            &proj.project_uid,
            CreateAutomationRuleInput {
                name: "Weekly Status Report".to_owned(),
                description: "Generate weekly report".to_owned(),
                template_key: None,
                trigger_type: "schedule".to_owned(),
                schedule_spec: ScheduleSpec::default(),
                timezone: "UTC".to_owned(),
                filter: json!({}),
                action_type: "generate_report".to_owned(),
                action_config: json!({}),
                executor_kind: "human".to_owned(),
                executor_uid: Some("usr-root-auto".to_owned()),
                approval_threshold: "preauth_low_risk".to_owned(),
                preauth_uid: Some("pre-t160-auto".to_owned()),
                max_runs_per_day: Some(10),
                max_trigger_depth: Some(3),
                notify_on_failure_uid: Some("usr-root-auto".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
            },
            "req-auto-rep-create",
            now + 10,
        )
        .await
        .expect("create report rule");
    automations
        .set_rule_enabled(
            "usr-root-auto",
            &report_rule.rule_uid,
            Some(true),
            "req-auto-rep-en",
            now + 20,
        )
        .await
        .expect("enable report rule");
    let rep_run = automations
        .execute_rule_for_target(
            &report_rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("schedule".to_owned()),
                target_key: Some("weekly-01".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-auto-rep-run",
            now + 30,
        )
        .await
        .expect("execute report rule");
    assert_eq!(rep_run.status, "succeeded");
    let report_duid = rep_run
        .created_resource_uid
        .clone()
        .expect("report doc uid");

    let rep_vers = docs
        .list_versions(&report_duid, root_id)
        .await
        .expect("list report doc versions");
    assert_eq!(rep_vers.len(), 1);
    let rep_v1 = docs
        .replay_version(&report_duid, root_id, 1)
        .await
        .expect("replay report doc v1");
    assert!(rep_v1.plain_text.contains("Weekly Status Report"));

    // 2. run_autofill -> MUST sync tbl_typed_indexes for indexed target column!
    let tbl = tables
        .create_table(
            &proj.project_uid,
            "Tickets",
            "",
            Some(vec![
                CreateFieldInput {
                    name: "Summary".to_owned(),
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
                    name: "Category".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-root-auto",
        )
        .await
        .expect("create tickets table");
    let summary_fuid = tbl.fields[0].field_uid.clone();
    let category_fuid = tbl.fields[1].field_uid.clone();

    let mut rec_vals = Map::new();
    rec_vals.insert(
        summary_fuid.clone(),
        Value::String("Login timeout".to_owned()),
    );
    let rec = tables
        .create_record(
            &proj.project_uid,
            &tbl.table_uid,
            rec_vals,
            None,
            "usr-root-auto",
        )
        .await
        .expect("create ticket record");

    let fill_rule = automations
        .create_rule(
            "usr-root-auto",
            &proj.project_uid,
            CreateAutomationRuleInput {
                name: "Auto Categorize Ticket".to_owned(),
                description: "Autofill category".to_owned(),
                template_key: None,
                trigger_type: "schedule".to_owned(),
                schedule_spec: ScheduleSpec::default(),
                timezone: "UTC".to_owned(),
                filter: json!({}),
                action_type: "run_autofill".to_owned(),
                action_config: json!({
                    "table_uid": tbl.table_uid,
                    "target_field_uid": category_fuid,
                    "fill_value": "AuthIncident",
                }),
                executor_kind: "human".to_owned(),
                executor_uid: Some("usr-root-auto".to_owned()),
                approval_threshold: "preauth_low_risk".to_owned(),
                preauth_uid: Some("pre-t160-auto".to_owned()),
                max_runs_per_day: Some(10),
                max_trigger_depth: Some(3),
                notify_on_failure_uid: Some("usr-root-auto".to_owned()),
                table_uid: Some(tbl.table_uid.clone()),
                referenced_field_uids: vec![category_fuid.clone()],
            },
            "req-auto-fill-create",
            now + 40,
        )
        .await
        .expect("create autofill rule");
    automations
        .set_rule_enabled(
            "usr-root-auto",
            &fill_rule.rule_uid,
            Some(true),
            "req-auto-fill-en",
            now + 50,
        )
        .await
        .expect("enable autofill rule");
    let fill_run = automations
        .execute_rule_for_target(
            &fill_rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("schedule".to_owned()),
                target_key: Some(rec.record_uid.clone()),
                ..ExecuteTargetInput::default()
            },
            "req-auto-fill-run",
            now + 60,
        )
        .await
        .expect("execute autofill rule");
    assert_eq!(fill_run.status, "succeeded");

    let indexed_val: Option<String> = pool
        .read({
            let ruid = rec.record_uid.clone();
            let cfuid = category_fuid.clone();
            move |conn| {
                let v: Option<String> = conn
                    .query_row(
                        "SELECT ti.text_val
                         FROM tbl_typed_indexes ti
                         JOIN tbl_records r ON r.id = ti.record_id
                         JOIN tbl_fields f ON f.id = ti.field_id
                         WHERE r.record_uid = ?1 AND f.field_uid = ?2",
                        params![ruid, cfuid],
                        |r| r.get(0),
                    )
                    .ok();
                Ok(v)
            }
        })
        .await
        .expect("read typed index after autofill");
    assert_eq!(indexed_val.as_deref(), Some("AuthIncident"));

    let _ = fs::remove_dir_all(&dir);
}
