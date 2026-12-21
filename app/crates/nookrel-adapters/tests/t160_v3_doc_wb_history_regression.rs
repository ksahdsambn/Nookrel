//! T160 Attempt 3 Regression Suite:
//! 1. AI execution `doc/create`, `doc/patch_blocks` (A05), `doc/update`, and `restore_run_batch`
//!    all persist canonical `doc_deltas` + `doc_snapshots` + `doc_blocks` so `list_versions`,
//!    `diff_versions`, and `restore_version` NEVER return 404 or lose block state.
//! 2. `ProjectTemplateService::create_from_template` persists canonical starter doc history.
//! 3. AI execution `tbl_record/update` + `restore_run_batch` keep `tbl_typed_indexes`,
//!    `tbl_record_history`, and downstream `Formula` recalculation in sync.
//! 4. Workbook XLSX import (`v1`), CSV import (`import_csv_to_sheet`), and Background Recalc
//!    (`WorkbookJobService`) persist valid BLAKE3 `VersionManifest` rows in `wb_versions`
//!    so `list_versions` and `restore_version` NEVER fail with `manifest_corrupt` or `404`.

use nookrel_adapters::activity::ActivityService;
use nookrel_adapters::ai_approvals::{AiApprovalService, ApprovePlanInput};
use nookrel_adapters::ai_change_plans::{
    AiChangePlanService, CreateChangePlanInput, CreateChangePlanItemInput,
};
use nookrel_adapters::ai_execution::{AiExecutionService, AiRunStatus, CreateRunInput};
use nookrel_adapters::ai_policy::AiPolicyService;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::documents::{DocBlockInput, DocumentService};
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::notifications::NotificationService;
use nookrel_adapters::project_templates::{CreateFromTemplateInput, ProjectTemplateService};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::table_formula::FormulaService;
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use nookrel_adapters::workbook_csv::import_csv_to_sheet;
use nookrel_adapters::workbook_jobs::{WorkbookJobPayload, WorkbookJobService};
use nookrel_adapters::workbook_xlsx_io::{export_workbook_xlsx, import_xlsx_workbook};
use nookrel_adapters::workbooks::{CellPatchInput, WorkbookService, workbook_resource_key};
use nookrel_domain::workbook_calc::DateSystem;
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t160v3-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_760_000_000_000)
}

async fn seed_admin(pool: &Arc<DbPool>, user_uid: &str, username: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t160v3', 'T160v3 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'zh-CN', 'human', 'active', ?4, ?4)",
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
    .expect("seed admin")
}

#[allow(clippy::too_many_arguments)]
async fn execute_approved_item(
    plans: &AiChangePlanService,
    approvals: &AiApprovalService,
    execution: &AiExecutionService,
    actor_uid: &str,
    puid: &str,
    title: &str,
    item: CreateChangePlanItemInput,
    tag: &str,
) -> nookrel_adapters::ai_execution::AiRunDetail {
    let plan = plans
        .create_plan(
            actor_uid,
            true,
            &format!("req-pl-{tag}"),
            puid,
            CreateChangePlanInput {
                session_uid: None,
                executor_uid: None,
                channel: Some("builtin_ai".to_owned()),
                title: title.to_owned(),
                scope: json!({ "project_uid": puid }),
                expires_in_secs: Some(3600),
                source_inputs: vec![],
                items: vec![item],
            },
        )
        .await
        .expect("create plan");
    let (_, apr) = approvals
        .submit_plan_for_approval(
            actor_uid,
            true,
            &format!("req-sub-{tag}"),
            puid,
            &plan.plan_uid,
            None,
        )
        .await
        .expect("submit plan");
    let approved = approvals
        .approve(
            actor_uid,
            true,
            &format!("req-apr-{tag}"),
            puid,
            &apr.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve plan");
    let run = execution
        .create_and_execute_run(
            actor_uid,
            true,
            &format!("req-run-{tag}"),
            puid,
            CreateRunInput {
                plan_uid: plan.plan_uid,
                approval_uid: Some(approved.approval_uid),
                idempotency_key: Some(format!("idem-{tag}")),
                ..CreateRunInput::default()
            },
            None,
        )
        .await
        .expect("execute run");
    assert_eq!(
        run.status,
        AiRunStatus::Succeeded,
        "run {tag} failed: {run:?}"
    );
    run
}

#[tokio::test]
async fn ai_doc_create_patch_update_rollback_and_template_preserve_diff_restore() {
    let dir = temp_dir("docs");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let docs = DocumentService::new(pool.clone());
    let templates = ProjectTemplateService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let plans = AiChangePlanService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
    let policy = AiPolicyService::new(pool.clone());
    let execution = AiExecutionService::new(
        pool.clone(),
        approvals.clone(),
        policy.clone(),
        edit_lock.clone(),
        notifications.clone(),
        activity.clone(),
    );

    let now = wall_now_ms();
    let admin_uid = "usr-admin-doc-v3";
    let admin_id = seed_admin(&pool, admin_uid, "admindocv3").await;
    let proj = projects
        .create_blank_project(
            admin_id,
            admin_uid,
            "req-p-doc",
            CreateProjectInput {
                name: "Doc History Regression".to_owned(),
                description: "Verify AI doc deltas/snapshots".to_owned(),
                icon: "file-text".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    // 1. AI doc/create writes canonical v1 doc_deltas + doc_snapshots
    let create_run = execute_approved_item(
        &plans,
        &approvals,
        &execution,
        admin_uid,
        &puid,
        "AI Create Doc",
        CreateChangePlanItemInput {
            item_key: "doc-c".to_owned(),
            resource_kind: "doc_document".to_owned(),
            resource_uid: None,
            action_kind: "create".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: vec![],
            source_refs: vec![],
            before: None,
            after: json!({
                "title": "AI Created Spec",
                "plain_text": "Block A\nBlock B",
                "blocks": [
                    { "block_uid": "blk-a", "block_type": "paragraph", "plain_text": "Block A" },
                    { "block_uid": "blk-b", "block_type": "paragraph", "plain_text": "Block B" }
                ]
            }),
            amount_delta: None,
            token_usage_estimate: Some(100),
        },
        "doc-create",
    )
    .await;
    let ai_doc_uid = create_run.steps[0]
        .resource_uid
        .clone()
        .expect("created doc_uid");
    let vers_c = docs
        .list_versions(&ai_doc_uid, admin_id)
        .await
        .expect("list versions for AI-created doc");
    assert_eq!(vers_c.len(), 1);
    assert_eq!(vers_c[0].version_no, 1);
    let rep_c = docs
        .replay_version(&ai_doc_uid, admin_id, 1)
        .await
        .expect("replay v1 of AI-created doc");
    assert_eq!(rep_c.blocks.len(), 2);

    // 2. Exact A05 flow: DocumentService doc (v1) -> AI doc/patch_blocks (v2) -> diff(1,2) -> restore(v1->v3)
    let doc = docs
        .create_document(
            &puid,
            admin_id,
            admin_uid,
            "Chinese Spec A05",
            vec![
                DocBlockInput {
                    block_uid: Some("blk-1".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!([{ "type": "text", "text": "Paragraph 1 untouched" }]),
                },
                DocBlockInput {
                    block_uid: Some("blk-2".to_owned()),
                    block_type: "paragraph".to_owned(),
                    attrs: json!({}),
                    content: json!([{ "type": "text", "text": "Paragraph 2 original" }]),
                },
            ],
            now,
        )
        .await
        .expect("create doc");
    let _patch_run = execute_approved_item(
        &plans,
        &approvals,
        &execution,
        admin_uid,
        &puid,
        "AI Selection Edit",
        CreateChangePlanItemInput {
            item_key: "doc-patch".to_owned(),
            resource_kind: "doc_document".to_owned(),
            resource_uid: Some(doc.doc_uid.clone()),
            action_kind: "patch_blocks".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: vec![],
            source_refs: vec![],
            before: Some(json!({ "current_version": 1 })),
            after: json!({
                "patched_blocks": [
                    { "block_uid": "blk-2", "plain_text": "Paragraph 2 rewritten by AI" }
                ]
            }),
            amount_delta: None,
            token_usage_estimate: Some(80),
        },
        "doc-patch",
    )
    .await;

    let vers_p = docs
        .list_versions(&doc.doc_uid, admin_id)
        .await
        .expect("list versions after patch_blocks");
    assert_eq!(vers_p.len(), 2);
    assert_eq!(vers_p[0].version_no, 2);

    let diff_1_2 = docs
        .diff_versions(&doc.doc_uid, admin_id, 1, 2)
        .await
        .expect("diff v1->v2 MUST succeed after AI patch_blocks");
    assert_eq!(diff_1_2.items.len(), 1);
    assert_eq!(diff_1_2.items[0].block_uid, "blk-2");
    assert_eq!(diff_1_2.items[0].change, "modified");
    assert_eq!(
        diff_1_2.items[0].after_text.as_deref(),
        Some("Paragraph 2 rewritten by AI")
    );

    let lease = docs
        .acquire_doc_lease(&doc.doc_uid, admin_id, admin_uid, "human", 60_000, now + 10)
        .await
        .expect("acquire doc lease");
    let restored = docs
        .restore_version(
            &doc.doc_uid,
            admin_id,
            admin_uid,
            &lease.lease_token,
            2,
            1,
            now + 20,
        )
        .await
        .expect("restore v1->v3");
    assert_eq!(restored.version_no, 3);
    docs.release_doc_lease(&doc.doc_uid, &lease.lease_token)
        .await
        .expect("release lease");

    // 3. AI doc/update (v3 -> v4) replacing blocks + AI restore_run_batch (v4 -> v5) restores blocks & history
    let upd_run = execute_approved_item(
        &plans,
        &approvals,
        &execution,
        admin_uid,
        &puid,
        "AI Full Update",
        CreateChangePlanItemInput {
            item_key: "doc-upd".to_owned(),
            resource_kind: "doc_document".to_owned(),
            resource_uid: Some(doc.doc_uid.clone()),
            action_kind: "update".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: vec![],
            source_refs: vec![],
            before: Some(json!({ "current_version": 3 })),
            after: json!({
                "title": "Updated Title v4",
                "plain_text": "Replaced block only",
                "blocks": [
                    { "block_uid": "blk-new", "block_type": "paragraph", "plain_text": "Replaced block only" }
                ]
            }),
            amount_delta: None,
            token_usage_estimate: Some(90),
        },
        "doc-upd",
    )
    .await;
    let diff_3_4 = docs
        .diff_versions(&doc.doc_uid, admin_id, 3, 4)
        .await
        .expect("diff v3->v4 after doc/update");
    assert!(diff_3_4.title_changed);
    assert!(diff_3_4.items.iter().any(|it| it.block_uid == "blk-new"));

    let rolled = execution
        .restore_run_batch(admin_uid, true, "req-rb-doc", &puid, &upd_run.run_uid, None)
        .await
        .expect("rollback doc/update run");
    assert_eq!(rolled.status, AiRunStatus::Restored);

    let after_rb = docs
        .get_document(&doc.doc_uid, admin_id, now + 50)
        .await
        .expect("get doc after rollback");
    assert_eq!(after_rb.current_version, 5);
    assert_eq!(after_rb.title, "Chinese Spec A05");
    assert_eq!(after_rb.blocks.len(), 2);
    assert_eq!(after_rb.blocks[0].block_uid, "blk-1");
    assert_eq!(after_rb.blocks[1].block_uid, "blk-2");
    assert_eq!(after_rb.blocks[1].plain_text, "Paragraph 2 original");

    let diff_4_5 = docs
        .diff_versions(&doc.doc_uid, admin_id, 4, 5)
        .await
        .expect("diff v4->v5 after AI rollback MUST succeed");
    assert!(diff_4_5.title_changed);
    assert!(diff_4_5.items.iter().any(|it| it.block_uid == "blk-2"));

    // 4. Template starter doc supports list_versions + replay_version
    let tpl_res = templates
        .create_from_template(
            admin_id,
            admin_uid,
            "req-tpl-v3",
            CreateFromTemplateInput {
                template_key: "asset_management".to_owned(),
                name: "Template Doc History".to_owned(),
                description: "Starter desc".to_owned(),
                home_template_uid: None,
                locale: Some("en".to_owned()),
            },
        )
        .await
        .expect("create from template");
    let starter_uid = &tpl_res.created_docs[0];
    let starter_vers = docs
        .list_versions(starter_uid, admin_id)
        .await
        .expect("starter doc versions");
    assert_eq!(starter_vers.len(), 1);
    let starter_rep = docs
        .replay_version(starter_uid, admin_id, 1)
        .await
        .expect("starter doc replay v1");
    assert_eq!(starter_rep.blocks.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ai_table_record_update_and_rollback_sync_index_history_and_formula() {
    let dir = temp_dir("tbl");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let plans = AiChangePlanService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
    let policy = AiPolicyService::new(pool.clone());
    let execution = AiExecutionService::new(
        pool.clone(),
        approvals.clone(),
        policy.clone(),
        edit_lock.clone(),
        notifications.clone(),
        activity.clone(),
    );

    let now = wall_now_ms();
    let admin_uid = "usr-admin-tbl-v3";
    let admin_id = seed_admin(&pool, admin_uid, "admintblv3").await;
    let proj = projects
        .create_blank_project(
            admin_id,
            admin_uid,
            "req-p-tbl",
            CreateProjectInput {
                name: "AI Table Sync".to_owned(),
                description: "Verify index/history/formula on AI tbl_record".to_owned(),
                icon: "table".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    let tbl = tables
        .create_table(
            &puid,
            "Orders",
            "Order lines",
            Some(vec![
                CreateFieldInput {
                    name: "Title".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: false,
                    is_unique: false,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Qty".to_owned(),
                    field_type: "integer".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: true,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Total".to_owned(),
                    field_type: "formula".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            admin_uid,
        )
        .await
        .expect("create table");
    let f_title = tbl.fields[0].field_uid.clone();
    let f_qty = tbl.fields[1].field_uid.clone();
    let f_total = tbl.fields[2].field_uid.clone();
    let formulas = FormulaService::new(pool.clone());
    formulas
        .save_field_formula(&puid, &tbl.table_uid, &f_total, "{Qty} * 10", admin_uid)
        .await
        .expect("save formula def");

    let mut init_vals = Map::new();
    init_vals.insert(f_title.clone(), json!("Order-1"));
    init_vals.insert(f_qty.clone(), json!(2));
    let rec = tables
        .create_record(&puid, &tbl.table_uid, init_vals, None, admin_uid)
        .await
        .expect("create record");

    let upd_run = execute_approved_item(
        &plans,
        &approvals,
        &execution,
        admin_uid,
        &puid,
        "AI Update Qty",
        CreateChangePlanItemInput {
            item_key: "rec-u".to_owned(),
            resource_kind: "tbl_record".to_owned(),
            resource_uid: Some(rec.record_uid.clone()),
            action_kind: "update".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: vec![],
            source_refs: vec![],
            before: Some(json!({ "version": 1 })),
            after: json!({ f_qty.clone(): 5 }),
            amount_delta: None,
            token_usage_estimate: Some(50),
        },
        "rec-upd",
    )
    .await;

    let ruid_c = rec.record_uid.clone();
    let f_qty_c = f_qty.clone();
    let f_total_c = f_total.clone();
    let (total_after_upd, idx_after_upd, hist_cnt_upd): (f64, i64, i64) = pool
        .read(move |conn| {
            let rid: i64 = conn.query_row(
                "SELECT id FROM tbl_records WHERE record_uid = ?1",
                params![ruid_c],
                |r| r.get(0),
            )?;
            let vj: String = conn.query_row(
                "SELECT value_json FROM tbl_computed_cache
                 WHERE record_id = ?1 AND field_uid = ?2",
                params![rid, f_total_c],
                |r| r.get(0),
            )?;
            let v: Value = serde_json::from_str(&vj).unwrap();
            let tot = v
                .as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                .unwrap_or(-1.0);
            let idx_num: i64 = conn.query_row(
                "SELECT ti.int_val FROM tbl_typed_indexes ti
                 JOIN tbl_fields f ON f.id = ti.field_id
                 WHERE ti.record_id = ?1 AND f.field_uid = ?2",
                params![rid, f_qty_c],
                |r| r.get(0),
            )?;
            let hcnt: i64 = conn.query_row(
                "SELECT COUNT(*) FROM tbl_record_history WHERE record_id = ?1",
                params![rid],
                |r| r.get(0),
            )?;
            Ok((tot, idx_num, hcnt))
        })
        .await
        .expect("read post-update state");
    assert_eq!(
        total_after_upd, 50.0,
        "formula MUST recalc after AI tbl_record update"
    );
    assert_eq!(
        idx_after_upd, 5,
        "typed index MUST sync after AI tbl_record update"
    );
    assert!(
        hist_cnt_upd >= 1,
        "record history MUST append after AI tbl_record update"
    );

    let rolled = execution
        .restore_run_batch(admin_uid, true, "req-rb-tbl", &puid, &upd_run.run_uid, None)
        .await
        .expect("rollback tbl_record run");
    assert_eq!(rolled.status, AiRunStatus::Restored);

    let ruid_c2 = rec.record_uid.clone();
    let f_qty_c2 = f_qty.clone();
    let f_total_c2 = f_total.clone();
    let (total_after_rb, idx_after_rb, hist_cnt_rb): (f64, i64, i64) = pool
        .read(move |conn| {
            let rid: i64 = conn.query_row(
                "SELECT id FROM tbl_records WHERE record_uid = ?1",
                params![ruid_c2],
                |r| r.get(0),
            )?;
            let vj: String = conn.query_row(
                "SELECT value_json FROM tbl_computed_cache
                 WHERE record_id = ?1 AND field_uid = ?2",
                params![rid, f_total_c2],
                |r| r.get(0),
            )?;
            let v: Value = serde_json::from_str(&vj).unwrap();
            let tot = v
                .as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                .unwrap_or(-1.0);
            let idx_num: i64 = conn.query_row(
                "SELECT ti.int_val FROM tbl_typed_indexes ti
                 JOIN tbl_fields f ON f.id = ti.field_id
                 WHERE ti.record_id = ?1 AND f.field_uid = ?2",
                params![rid, f_qty_c2],
                |r| r.get(0),
            )?;
            let hcnt: i64 = conn.query_row(
                "SELECT COUNT(*) FROM tbl_record_history WHERE record_id = ?1",
                params![rid],
                |r| r.get(0),
            )?;
            Ok((tot, idx_num, hcnt))
        })
        .await
        .expect("read post-rollback state");
    assert_eq!(
        total_after_rb, 20.0,
        "formula MUST recalc after AI tbl_record rollback"
    );
    assert_eq!(
        idx_after_rb, 2,
        "typed index MUST sync after AI tbl_record rollback"
    );
    assert!(
        hist_cnt_rb > hist_cnt_upd,
        "record history MUST append on rollback"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn workbook_xlsx_csv_and_bg_recalc_versions_restore_cleanly() {
    let dir = temp_dir("wb");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let wb_svc = WorkbookService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let wb_jobs = WorkbookJobService::new(pool.clone(), edit_lock.clone(), dir.join("artifacts"));

    let now = wall_now_ms();
    let admin_uid = "usr-admin-wb-v3";
    let admin_id = seed_admin(&pool, admin_uid, "adminwbv3").await;
    let proj = projects
        .create_blank_project(
            admin_id,
            admin_uid,
            "req-p-wb",
            CreateProjectInput {
                name: "WB Manifest Regression".to_owned(),
                description: "Verify XLSX/CSV/BgRecalc wb_versions manifests".to_owned(),
                icon: "grid".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(admin_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    // 1. Create seed workbook -> patch A1="HelloXlsx", B1=42 -> export XLSX
    let seed_wb = wb_svc
        .create_workbook(
            puid.clone(),
            "SeedWB".to_owned(),
            DateSystem::Date1900,
            admin_uid.to_owned(),
            now,
        )
        .await
        .expect("create seed wb");
    let seed_sheet = seed_wb.sheets[0].sheet_uid.clone();
    let seed_lease = edit_lock
        .acquire_lease(
            &workbook_resource_key(&seed_wb.workbook_uid),
            admin_uid,
            "human",
            60_000,
            now,
        )
        .await
        .expect("seed lease");
    wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            seed_wb.workbook_uid.clone(),
            admin_uid.to_owned(),
            Some(seed_lease.lease_token.clone()),
            1,
            vec![
                CellPatchInput {
                    sheet_uid: seed_sheet.clone(),
                    row: 0,
                    col: 0,
                    input: Some("HelloXlsx".to_owned()),
                    number_format: None,
                    style: None,
                },
                CellPatchInput {
                    sheet_uid: seed_sheet.clone(),
                    row: 0,
                    col: 1,
                    input: Some("42".to_owned()),
                    number_format: None,
                    style: None,
                },
            ],
            None,
            now + 5,
        )
        .await
        .expect("patch seed wb");
    let (_, xlsx_bytes) = export_workbook_xlsx(&pool, puid.clone(), seed_wb.workbook_uid.clone())
        .await
        .expect("export seed xlsx");

    // 2. Import XLSX (v1) -> edit A1 -> restore_version(target=1) MUST succeed without manifest_corrupt!
    let imported = import_xlsx_workbook(
        &pool,
        &wb_svc,
        puid.clone(),
        "ImportedXlsx".to_owned(),
        xlsx_bytes,
        admin_uid.to_owned(),
        now + 10,
    )
    .await
    .expect("import xlsx");
    let wb_uid = imported.workbook.workbook_uid.clone();
    let sheet_uid = imported.workbook.sheets[0].sheet_uid.clone();
    let lease = edit_lock
        .acquire_lease(
            &workbook_resource_key(&wb_uid),
            admin_uid,
            "human",
            60_000,
            now + 15,
        )
        .await
        .expect("imported wb lease");
    wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            1,
            vec![CellPatchInput {
                sheet_uid: sheet_uid.clone(),
                row: 0,
                col: 0,
                input: Some("MutatedAfterImport".to_owned()),
                number_format: None,
                style: None,
            }],
            None,
            now + 20,
        )
        .await
        .expect("mutate imported wb");

    let rest_v1 = wb_svc
        .restore_version(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            1,
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            now + 30,
        )
        .await
        .expect("restore XLSX import v1 MUST succeed");
    assert_eq!(rest_v1.current_version, 3);
    let chunks_v1 = wb_svc
        .get_chunks(puid.clone(), wb_uid.clone(), Some(sheet_uid.clone()))
        .await
        .expect("read chunks after v1 restore");
    let a1_v1 = chunks_v1
        .iter()
        .find_map(|c| c.cells.get("0,0"))
        .map(|c| c.display_text.clone());
    assert_eq!(a1_v1.as_deref(), Some("HelloXlsx"));

    // 3. Import CSV into sheet (v4) -> mutate A2 (v5) -> restore_version(target=4) MUST succeed!
    let (after_csv, _) = import_csv_to_sheet(
        &pool,
        &wb_svc,
        &edit_lock,
        puid.clone(),
        wb_uid.clone(),
        sheet_uid.clone(),
        b"Code,Val\n00123,77\n".to_vec(),
        None,
        None,
        admin_uid.to_owned(),
        Some(lease.lease_token.clone()),
        now + 40,
    )
    .await
    .expect("import csv");
    let csv_ver = after_csv.current_version;
    let vers_after_csv = wb_svc
        .list_versions(puid.clone(), wb_uid.clone())
        .await
        .expect("list versions after csv");
    assert!(
        vers_after_csv.iter().any(|v| v.version == csv_ver),
        "wb_versions MUST contain CSV import version {csv_ver}"
    );
    wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            csv_ver,
            vec![CellPatchInput {
                sheet_uid: sheet_uid.clone(),
                row: 1,
                col: 0,
                input: Some("OVERWRITTEN".to_owned()),
                number_format: None,
                style: None,
            }],
            None,
            now + 50,
        )
        .await
        .expect("mutate after csv");
    let rest_csv = wb_svc
        .restore_version(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            csv_ver,
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            now + 60,
        )
        .await
        .expect("restore CSV import version MUST succeed");
    let chunks_csv = wb_svc
        .get_chunks(puid.clone(), wb_uid.clone(), Some(sheet_uid.clone()))
        .await
        .expect("chunks after csv restore");
    let a2_csv = chunks_csv
        .iter()
        .find_map(|c| c.cells.get("1,0"))
        .map(|c| c.display_text.clone());
    assert_eq!(a2_csv.as_deref(), Some("00123"));

    // 4. Add formula C2="=B2*2" -> run Background Recalc job -> mutate B2 -> restore to bg-recalc version!
    let pre_bg = wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            rest_csv.current_version,
            vec![CellPatchInput {
                sheet_uid: sheet_uid.clone(),
                row: 1,
                col: 2,
                input: Some("=B2*2".to_owned()),
                number_format: None,
                style: None,
            }],
            None,
            now + 70,
        )
        .await
        .expect("patch formula cell");
    let job = wb_jobs
        .enqueue_job(
            WorkbookJobPayload {
                project_uid: puid.clone(),
                workbook_uid: wb_uid.clone(),
                job_kind: "recalc".to_owned(),
                source_version: pre_bg.version,
                actor_uid: admin_uid.to_owned(),
                lease_token: Some(lease.lease_token.clone()),
                sheet_uid: Some(sheet_uid.clone()),
                print_area: None,
                locale: Some("en".to_owned()),
                idempotency_key: Some("bg-recalc-v3".to_owned()),
            },
            0,
        )
        .await
        .expect("enqueue bg recalc");
    assert!(
        wb_jobs
            .process_next_job("worker-t160v3")
            .await
            .expect("process bg recalc")
    );
    let job_st = wb_jobs
        .get_job_status(&wb_uid, &job.job_id)
        .await
        .expect("job status");
    let bg_ver = job_st
        .published_version
        .expect("background recalc must publish version");

    wb_svc
        .patch_cells(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            bg_ver,
            vec![CellPatchInput {
                sheet_uid: sheet_uid.clone(),
                row: 1,
                col: 1,
                input: Some("999".to_owned()),
                number_format: None,
                style: None,
            }],
            None,
            now + 80,
        )
        .await
        .expect("mutate after bg recalc");
    wb_svc
        .restore_version(
            &edit_lock,
            puid.clone(),
            wb_uid.clone(),
            bg_ver,
            admin_uid.to_owned(),
            Some(lease.lease_token.clone()),
            now + 90,
        )
        .await
        .expect("restore Background Recalc version MUST succeed without manifest_corrupt");
    let chunks_bg = wb_svc
        .get_chunks(puid.clone(), wb_uid.clone(), Some(sheet_uid.clone()))
        .await
        .expect("chunks after bg recalc restore");
    let b2_bg = chunks_bg
        .iter()
        .find_map(|c| c.cells.get("1,1"))
        .map(|c| c.display_text.clone());
    assert_eq!(b2_bg.as_deref(), Some("77"));

    let _ = fs::remove_dir_all(&dir);
}
