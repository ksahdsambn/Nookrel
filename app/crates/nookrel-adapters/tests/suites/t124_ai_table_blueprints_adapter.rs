//! T124 Adapter Tests: AI Table Blueprint Creation (Vendors + Assets),
//! Zero-Write Preview, Circular Formula Detection with Full Cycle Path,
//! Idempotent Commit (Zero Duplicates), Physical Separation of `tbl_sample_records`
//! from `tbl_records`, Sample Promote/Delete, and Live Vendor Rollup + Monthly
//! Grouped Totals Computation.

use nookrel_adapters::ai_approvals::{AiApprovalService, ApprovePlanInput};
use nookrel_adapters::ai_change_plans::AiChangePlanService;
use nookrel_adapters::ai_table_blueprints::{
    AiTableBlueprintError, AiTableBlueprintService, BlueprintFieldDraft, BlueprintTableDraft,
    CommitTableBlueprintInput, PreviewTableBlueprintInput,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::notifications::NotificationService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::table_relations::RelationService;
use nookrel_adapters::table_views::{ActorContext, RecordQueryInput, TableViewsService};
use nookrel_adapters::tables::TableService;
use rusqlite::params;
use serde_json::{Map, json};
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t124-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    crate::test_support::TempDirGuard::from_existing(dir)
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_750_000_000_000)
}

async fn seed_user(pool: &Arc<DbPool>, user_uid: &str, username: &str, team_role: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let tr = team_role.to_owned();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t124', 'T124 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, tr, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t124_blueprint_preview_cycle_reject_idempotent_commit_samples_and_rollups() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let relations = RelationService::new(pool.clone());
    let views = TableViewsService::new(pool.clone());
    let change_plans = AiChangePlanService::new(pool.clone());
    let notifications = NotificationService::new(pool.clone());
    let edit_lock = EditLockService::new(pool.clone());
    let approvals = AiApprovalService::new(pool.clone(), notifications, edit_lock);
    let blueprints = AiTableBlueprintService::new(pool.clone(), change_plans);

    let alice_id = seed_user(&pool, "usr-alice-124", "alice124", "root_admin").await;
    let now = wall_now_ms();
    let proj = projects
        .create_blank_project(
            alice_id,
            "usr-alice-124",
            "req-p124",
            CreateProjectInput {
                name: "T124 AI Tables Project".to_owned(),
                description: "Asset & Vendor blueprints".to_owned(),
                icon: "table".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(alice_id),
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

    // -------------------------------------------------------------------------
    // 1. Circular formula MUST be rejected in preview with full cycle path & ZERO writes!
    // -------------------------------------------------------------------------
    let cyclic_err = blueprints
        .preview_blueprint(
            "usr-alice-124",
            true,
            "req-cyc-1",
            &puid,
            PreviewTableBlueprintInput {
                prompt: "Create cyclic table".to_owned(),
                preset: Some("custom".to_owned()),
                idempotency_key: None,
                include_samples: false,
                tables: vec![BlueprintTableDraft {
                    table_key: "budget".to_owned(),
                    name: "Budget".to_owned(),
                    description: "Cyclic test".to_owned(),
                    fields: vec![
                        BlueprintFieldDraft {
                            field_key: "title".to_owned(),
                            name: "Title".to_owned(),
                            field_type: "text".to_owned(),
                            purpose: "Name".to_owned(),
                            is_primary: true,
                            is_required: true,
                            options: Vec::new(),
                            config: json!({}),
                            formula_expression: None,
                            relation_target_table_key: None,
                            relation: None,
                            rollup: None,
                            lookup: None,
                        },
                        BlueprintFieldDraft {
                            field_key: "col_a".to_owned(),
                            name: "Col A".to_owned(),
                            field_type: "formula".to_owned(),
                            purpose: "Cyclic A".to_owned(),
                            is_primary: false,
                            is_required: false,
                            options: Vec::new(),
                            config: json!({}),
                            formula_expression: Some("{col_b} + 1".to_owned()),
                            relation_target_table_key: None,
                            relation: None,
                            rollup: None,
                            lookup: None,
                        },
                        BlueprintFieldDraft {
                            field_key: "col_b".to_owned(),
                            name: "Col B".to_owned(),
                            field_type: "formula".to_owned(),
                            purpose: "Cyclic B".to_owned(),
                            is_primary: false,
                            is_required: false,
                            options: Vec::new(),
                            config: json!({}),
                            formula_expression: Some("{col_a} + 1".to_owned()),
                            relation_target_table_key: None,
                            relation: None,
                            rollup: None,
                            lookup: None,
                        },
                    ],
                    views: Vec::new(),
                    sample_records: Vec::new(),
                }],
            },
        )
        .await
        .expect_err("circular formula must be rejected");
    match cyclic_err {
        AiTableBlueprintError::CircularFormula {
            cycle_path,
            cycle_display,
            ..
        } => {
            assert!(
                cycle_path.len() >= 3,
                "expected full cycle path, got {cycle_path:?}"
            );
            assert!(
                cycle_display.contains("->"),
                "expected readable cycle path display, got {cycle_display}"
            );
        }
        other => panic!("expected CircularFormula, got {other:?}"),
    }
    assert_eq!(tables.list_tables(&puid).await.expect("list").len(), 0);

    // -------------------------------------------------------------------------
    // 2. Asset + Vendor Blueprint Preview -> ZERO tables created prior to approval/commit
    // -------------------------------------------------------------------------
    let prev = blueprints
        .preview_blueprint(
            "usr-alice-124",
            true,
            "req-bp-prev",
            &puid,
            PreviewTableBlueprintInput {
                prompt: "Create Vendors and Assets tables with monthly fee formula, vendor rollup, monthly grouped view, and due view".to_owned(),
                preset: Some("asset_vendor".to_owned()),
                idempotency_key: Some("idem-assets-vendors-124".to_owned()),
                include_samples: true,
                tables: Vec::new(),
            },
        )
        .await
        .expect("preview asset+vendor blueprint");

    assert_eq!(prev.blueprint.status, "preview");
    assert_eq!(prev.blueprint.tables.len(), 2);
    assert_eq!(prev.blueprint.draft_schema.tables.len(), 2);
    assert!(prev.blueprint.formula_validations.iter().all(|v| v.valid));
    assert_eq!(
        tables.list_tables(&puid).await.expect("list tables").len(),
        0,
        "preview MUST create zero tables"
    );

    // Approve Change Plan & commit blueprint!
    let (_, apr) = approvals
        .submit_plan_for_approval(
            "usr-alice-124",
            true,
            "req-bp-sub",
            &puid,
            &prev.plan.plan_uid,
            None,
        )
        .await
        .expect("submit bp plan");
    approvals
        .approve(
            "usr-alice-124",
            true,
            "req-bp-apr",
            &puid,
            &apr.approval_uid,
            ApprovePlanInput::default(),
            None,
        )
        .await
        .expect("approve bp plan");

    let committed = blueprints
        .commit_blueprint(
            "usr-alice-124",
            alice_id,
            true,
            "req-bp-commit",
            &puid,
            &prev.blueprint.blueprint_uid,
            CommitTableBlueprintInput {
                approval_uid: Some(apr.approval_uid.clone()),
                confirmed: true,
                idempotency_key: Some("idem-assets-vendors-124".to_owned()),
            },
        )
        .await
        .expect("commit blueprint");
    assert!(!committed.idempotent_replay);
    assert_eq!(committed.created_tables.len(), 2);
    assert_eq!(committed.created_sample_count, 5);
    assert_eq!(
        committed.real_record_count, 0,
        "real tbl_records MUST be 0 on AI table creation (samples strictly isolated!)"
    );

    // Duplicate commit with same idempotency_key -> idempotent replay, ZERO duplicate tables/views/samples!
    let replay = blueprints
        .commit_blueprint(
            "usr-alice-124",
            alice_id,
            true,
            "req-bp-commit-2",
            &puid,
            &prev.blueprint.blueprint_uid,
            CommitTableBlueprintInput {
                approval_uid: None,
                confirmed: true,
                idempotency_key: Some("idem-assets-vendors-124".to_owned()),
            },
        )
        .await
        .expect("idempotent replay commit");
    assert!(replay.idempotent_replay);
    assert_eq!(replay.created_table_uids, committed.created_table_uids);
    assert_eq!(
        tables.list_tables(&puid).await.expect("list tables").len(),
        2,
        "duplicate commit MUST NOT create duplicate tables"
    );

    let vendors_summary = committed
        .created_tables
        .iter()
        .find(|t| t.table_key == "vendors")
        .expect("vendors table");
    let assets_summary = committed
        .created_tables
        .iter()
        .find(|t| t.table_key == "assets")
        .expect("assets table");

    // Verify isolated sample records exist in `tbl_sample_records` while `tbl_records` has 0 rows!
    let vendor_samples = blueprints
        .list_sample_records("usr-alice-124", true, &vendors_summary.table_uid)
        .await
        .expect("list vendor samples");
    assert!(vendor_samples.is_sample_isolated);
    assert_eq!(vendor_samples.total, 2);

    let asset_samples = blueprints
        .list_sample_records("usr-alice-124", true, &assets_summary.table_uid)
        .await
        .expect("list asset samples");
    assert_eq!(asset_samples.total, 3);

    let real_assets_before = tables
        .list_records(
            &puid,
            &assets_summary.table_uid,
            None,
            None,
            None,
            "usr-alice-124",
        )
        .await
        .expect("list real assets");
    assert_eq!(real_assets_before.records.len(), 0);

    // -------------------------------------------------------------------------
    // 3. Add real Vendor + real Assets -> verify Vendor rollup ($70 USD, count=3),
    //    Asset annual_fee formula ($120/$240/$480), and Monthly Fee Breakdown view groups!
    // -------------------------------------------------------------------------
    let v_name_f = &vendors_summary.field_uids["vendor_name"];
    let v_cat_f = &vendors_summary.field_uids["category"];
    let v_status_f = &vendors_summary.field_uids["status"];
    let v_total_fee_f = &vendors_summary.field_uids["total_monthly_fee"];
    let v_asset_cnt_f = &vendors_summary.field_uids["asset_count"];

    let mut v_vals = Map::new();
    v_vals.insert(v_name_f.clone(), json!("Alpha Cloud Prod"));
    v_vals.insert(v_cat_f.clone(), json!("Cloud"));
    v_vals.insert(v_status_f.clone(), json!("Active"));
    let vendor_rec = tables
        .create_record(
            &puid,
            &vendors_summary.table_uid,
            v_vals,
            None,
            "usr-alice-124",
        )
        .await
        .expect("create real vendor");

    let a_name_f = &assets_summary.field_uids["asset_name"];
    let a_status_f = &assets_summary.field_uids["status"];
    let a_fee_f = &assets_summary.field_uids["monthly_fee"];
    let a_due_f = &assets_summary.field_uids["due_date"];
    let a_vendor_rel_f = &assets_summary.field_uids["vendor"];
    let a_annual_f = &assets_summary.field_uids["annual_fee"];

    for (name, fee, due) in [
        ("Web-01", 10, "2026-12-10"),
        ("Web-02", 20, "2026-12-20"),
        ("DB-01", 40, "2027-01-05"),
    ] {
        let mut a_vals = Map::new();
        a_vals.insert(a_name_f.clone(), json!(name));
        a_vals.insert(a_status_f.clone(), json!("Active"));
        a_vals.insert(a_fee_f.clone(), json!({ "amount": fee, "currency": "USD" }));
        a_vals.insert(a_due_f.clone(), json!(due));
        let asset_rec = tables
            .create_record(
                &puid,
                &assets_summary.table_uid,
                a_vals,
                None,
                "usr-alice-124",
            )
            .await
            .expect("create real asset");

        relations
            .set_record_links(
                &puid,
                a_vendor_rel_f,
                &asset_rec.record_uid,
                std::slice::from_ref(&vendor_rec.record_uid),
                true,
                false,
                "usr-alice-124",
            )
            .await
            .expect("link asset to vendor");
    }

    // Verify Vendor rollup fields evaluate accurately (ONLY real records: $10+$20+$40 = $70 USD, count = 3;
    // sample records MUST NOT leak into real rollups!).
    let vendor_rows = tables
        .list_records(
            &puid,
            &vendors_summary.table_uid,
            None,
            None,
            None,
            "usr-alice-124",
        )
        .await
        .expect("list real vendors");
    assert_eq!(vendor_rows.records.len(), 1);
    let v_row = &vendor_rows.records[0];
    assert_eq!(
        v_row.values.get(v_total_fee_f),
        Some(&json!({ "amount": "70.00", "currency": "USD" })),
        "vendor rollup total_monthly_fee must equal exact 70.00 USD"
    );
    assert_eq!(
        v_row.values.get(v_asset_cnt_f),
        Some(&json!(3)),
        "vendor rollup asset_count must equal 3 (excluding isolated samples)"
    );

    // Verify Assets "Monthly Fee Breakdown" grouped view computes monthly totals (2026-12: 30.0, 2027-01: 40.0)
    // and annual_fee formula evaluates to 120.00 / 240.00 / 480.00 USD!
    let monthly_view_uid = &assets_summary.view_uids["assets_monthly"];
    let actor_ctx = ActorContext {
        user_id: alice_id,
        actor_uid: "usr-alice-124".to_owned(),
        actor_kind: "human".to_owned(),
    };
    let monthly_query = views
        .query_records(
            &puid,
            &assets_summary.table_uid,
            RecordQueryInput {
                view_uid: Some(monthly_view_uid.clone()),
                ..RecordQueryInput::default()
            },
            &actor_ctx,
        )
        .await
        .expect("query monthly grouped view");
    assert_eq!(
        monthly_query.total_matched, 3,
        "only 3 real assets appear in view (samples isolated!)"
    );
    assert_eq!(monthly_query.groups.len(), 2);
    let dec_bucket = monthly_query
        .groups
        .iter()
        .find(|g| g.group_key == "2026-12")
        .expect("2026-12 bucket");
    assert_eq!(dec_bucket.count, 2);
    let dec_fee_agg = dec_bucket
        .aggregates
        .iter()
        .find(|a| a.field_uid == *a_fee_f)
        .expect("dec fee agg");
    assert_eq!(dec_fee_agg.currency_sums.get("USD").copied(), Some(30.0));

    let jan_bucket = monthly_query
        .groups
        .iter()
        .find(|g| g.group_key == "2027-01")
        .expect("2027-01 bucket");
    assert_eq!(jan_bucket.count, 1);
    let jan_fee_agg = jan_bucket
        .aggregates
        .iter()
        .find(|a| a.field_uid == *a_fee_f)
        .expect("jan fee agg");
    assert_eq!(jan_fee_agg.currency_sums.get("USD").copied(), Some(40.0));

    // Check annual_fee formula on DB-01 ($40 * 12 = $480.00 USD)
    let db01 = monthly_query
        .records
        .iter()
        .find(|r| r.values.get(a_name_f) == Some(&json!("DB-01")))
        .expect("DB-01 record");
    assert_eq!(
        db01.values.get(a_annual_f),
        Some(&json!({ "amount": "480.00", "currency": "USD" }))
    );

    // -------------------------------------------------------------------------
    // 4. Sample promote & delete (strictly separate from real records)
    // -------------------------------------------------------------------------
    let first_sample_uid = vendor_samples.items[0].sample_uid.clone();
    let promoted = blueprints
        .promote_sample_record(
            "usr-alice-124",
            true,
            &vendors_summary.table_uid,
            &first_sample_uid,
        )
        .await
        .expect("promote sample vendor");
    assert!(promoted.sample_deleted);
    assert_eq!(
        blueprints
            .list_sample_records("usr-alice-124", true, &vendors_summary.table_uid)
            .await
            .expect("list remaining samples")
            .total,
        1
    );
    assert_eq!(
        tables
            .list_records(
                &puid,
                &vendors_summary.table_uid,
                None,
                None,
                None,
                "usr-alice-124"
            )
            .await
            .expect("list vendors after promote")
            .records
            .len(),
        2
    );

    let cleared = blueprints
        .clear_sample_records("usr-alice-124", true, &assets_summary.table_uid)
        .await
        .expect("clear asset samples");
    assert_eq!(cleared, 3);
    assert_eq!(
        tables
            .list_records(
                &puid,
                &assets_summary.table_uid,
                None,
                None,
                None,
                "usr-alice-124"
            )
            .await
            .expect("real assets untouched after clearing samples")
            .records
            .len(),
        3
    );
}
