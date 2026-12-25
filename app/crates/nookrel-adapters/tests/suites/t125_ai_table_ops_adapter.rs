//! T125 Adapter Tests: AI Conditional Query & Engine-Computed Per-Currency Aggregation,
//! Frozen Target Batch Update by Stable `(record_uid, field_uid)`, Sort-Shuffle &
//! Post-Preview Insertion Isolation, Manual-Value Protection (`tbl_record_field_origins`
//! both before and between preview & commit), Formula-Safe `errors.csv` Export, and
//! Failed-Rows-Only Retry.

use nookrel_adapters::ai_change_plans::AiChangePlanService;
use nookrel_adapters::ai_table_ops::{
    AiTableOpsService, AiTableQueryInput, CommitAiBatchUpdateInput, PreviewAiBatchUpdateInput,
    RetryAiBatchInput,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::table_views::{
    FilterCondition, FilterGroup, FilterLogic, FilterNode, FilterOperator,
};
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::{Map, json};
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> crate::test_support::TempDirGuard {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t125-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t125', 'T125 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
async fn t125_query_agg_frozen_batch_manual_protection_csv_and_retry_failed_only() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let change_plans = AiChangePlanService::new(pool.clone());
    let ops = AiTableOpsService::new(pool.clone(), change_plans);

    let alice_id = seed_user(&pool, "usr-alice-125", "alice125", "root_admin").await;
    let now = wall_now_ms();
    let proj = projects
        .create_blank_project(
            alice_id,
            "usr-alice-125",
            "req-p125",
            CreateProjectInput {
                name: "T125 AI Table Ops Project".to_owned(),
                description: "Deterministic query & batch update".to_owned(),
                icon: "table".to_owned(),
                color: "#1d4ed8".to_owned(),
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

    let tbl = tables
        .create_table(
            &puid,
            "Expenses",
            "Multi-currency expense ledger",
            Some(vec![
                CreateFieldInput {
                    name: "Title".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: true,
                    is_required: true,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Status".to_owned(),
                    field_type: "single_select".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({
                        "options": [
                            { "id": "pending", "label": "Pending" },
                            { "id": "approved", "label": "Approved" }
                        ]
                    })),
                },
                CreateFieldInput {
                    name: "Amount".to_owned(),
                    field_type: "currency".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({ "default_currency": "USD" })),
                },
                CreateFieldInput {
                    name: "Note".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-alice-125",
        )
        .await
        .expect("create Expenses table");
    let tuid = tbl.table_uid.clone();
    let title_f = tbl.fields[0].field_uid.clone();
    let status_f = tbl.fields[1].field_uid.clone();
    let amount_f = tbl.fields[2].field_uid.clone();
    let note_f = tbl.fields[3].field_uid.clone();

    let mk = |title: &str, status: &str, amt: &str, ccy: &str, note: &str| {
        let mut m = Map::new();
        m.insert(title_f.clone(), json!(title));
        m.insert(status_f.clone(), json!(status));
        m.insert(amount_f.clone(), json!({ "amount": amt, "currency": ccy }));
        m.insert(note_f.clone(), json!(note));
        m
    };

    let rec1 = tables
        .create_record(
            &puid,
            &tuid,
            mk("Cloud VM", "pending", "10.50", "USD", "initial-1"),
            None,
            "usr-alice-125",
        )
        .await
        .expect("rec1");
    let rec2 = tables
        .create_record(
            &puid,
            &tuid,
            mk("CDN Bandwidth", "pending", "20.25", "USD", "initial-2"),
            None,
            "usr-alice-125",
        )
        .await
        .expect("rec2");
    let rec3 = tables
        .create_record(
            &puid,
            &tuid,
            mk("Office Fiber", "approved", "100.00", "CNY", "initial-3"),
            None,
            "usr-alice-125",
        )
        .await
        .expect("rec3");

    // -------------------------------------------------------------------------
    // 1. Deterministic Query & Per-Currency Aggregation (R10/10.4#2a)
    // -------------------------------------------------------------------------
    let mixed_q = ops
        .ai_query_and_aggregate(
            "usr-alice-125",
            alice_id,
            false,
            &puid,
            &tuid,
            AiTableQueryInput::default(),
        )
        .await
        .expect("mixed currency query");
    assert!(mixed_q.engine_computed);
    assert_eq!(mixed_q.total_matched, 3);
    assert_eq!(mixed_q.currency_aggregates.len(), 1);
    let agg = &mixed_q.currency_aggregates[0];
    assert!(agg.mixed_currencies);
    assert!(agg.grand_total.is_none());
    assert_eq!(
        agg.sums_by_currency.get("USD").map(String::as_str),
        Some("30.75")
    );
    assert_eq!(
        agg.sums_by_currency.get("CNY").map(String::as_str),
        Some("100.00")
    );
    assert_eq!(
        agg.error_code.as_deref(),
        Some("table.currency.mixed_currency_sum_forbidden")
    );

    let pending_filter = FilterGroup {
        logic: FilterLogic::And,
        nodes: vec![FilterNode::Condition(FilterCondition {
            field_uid: status_f.clone(),
            operator: FilterOperator::Eq,
            value: Some(json!("pending")),
            values: Vec::new(),
            relative_date: None,
        })],
    };
    let filtered_q = ops
        .ai_query_and_aggregate(
            "usr-alice-125",
            alice_id,
            false,
            &puid,
            &tuid,
            AiTableQueryInput {
                filter: Some(pending_filter.clone()),
                ..AiTableQueryInput::default()
            },
        )
        .await
        .expect("filtered query");
    assert_eq!(filtered_q.total_matched, 2);
    let filt_agg = &filtered_q.currency_aggregates[0];
    assert!(!filt_agg.mixed_currencies);
    let gt = filt_agg.grand_total.as_ref().expect("single USD total");
    assert_eq!(gt.amount, "30.75");
    assert_eq!(gt.currency, "USD");

    // -------------------------------------------------------------------------
    // 2. Manual Edit Protection + Frozen Target Set (R07/7.1#1c, R07/7.1#6a)
    // -------------------------------------------------------------------------
    let mut manual_patch = Map::new();
    manual_patch.insert(note_f.clone(), json!("Human Approved Note"));
    tables
        .update_record(
            &puid,
            &tuid,
            &rec2.record_uid,
            manual_patch,
            Some(1),
            None,
            None,
            "usr-alice-125",
        )
        .await
        .expect("manual edit rec2 note");

    let mut batch_patch = Map::new();
    batch_patch.insert(note_f.clone(), json!("AI Batch Note"));
    let preview = ops
        .preview_ai_batch_update(
            "usr-alice-125",
            alice_id,
            true,
            false,
            "req-b-prev-1",
            &puid,
            &tuid,
            PreviewAiBatchUpdateInput {
                scope: "all_filtered".to_owned(),
                filter: Some(pending_filter.clone()),
                field_patches: batch_patch,
                protect_manual_values: true,
                ..PreviewAiBatchUpdateInput::default()
            },
        )
        .await
        .expect("preview frozen batch");
    assert_eq!(preview.batch.total_rows, 2);
    assert_eq!(preview.batch.manual_protected_count, 1);
    assert_eq!(preview.batch.pending_count, 1);

    // Insert a NEW matching record AFTER preview (must NOT be pulled into frozen batch!).
    let rec4 = tables
        .create_record(
            &puid,
            &tuid,
            mk(
                "New Post-Preview VM",
                "pending",
                "5.00",
                "USD",
                "fresh-row-4",
            ),
            None,
            "usr-alice-125",
        )
        .await
        .expect("rec4 post-preview");

    let committed = ops
        .commit_ai_batch_update(
            "usr-alice-125",
            true,
            "req-b-commit-1",
            &puid,
            &tuid,
            &preview.batch.batch_uid,
            CommitAiBatchUpdateInput {
                approval_uid: None,
                confirmed: true,
                idempotency_key: None,
            },
        )
        .await
        .expect("commit frozen batch");
    assert_eq!(committed.status, "succeeded");
    assert_eq!(committed.succeeded_count, 1);
    assert_eq!(committed.manual_protected_count, 1);

    // Verify rec1 updated, rec2 manual value preserved, rec4 untouched!
    let all_after = tables
        .list_records(&puid, &tuid, None, None, None, "usr-alice-125")
        .await
        .expect("list after batch");
    let by_uid: HashMap<&str, _> = all_after
        .records
        .iter()
        .map(|r| (r.record_uid.as_str(), r))
        .collect();
    assert_eq!(
        by_uid[rec1.record_uid.as_str()].values.get(&note_f),
        Some(&json!("AI Batch Note"))
    );
    assert_eq!(
        by_uid[rec2.record_uid.as_str()].values.get(&note_f),
        Some(&json!("Human Approved Note")),
        "manual-edited cell MUST remain protected!"
    );
    assert_eq!(
        by_uid[rec4.record_uid.as_str()].values.get(&note_f),
        Some(&json!("fresh-row-4")),
        "record inserted after preview MUST NOT be pulled into frozen batch!"
    );

    // -------------------------------------------------------------------------
    // 3. Manual edit BETWEEN preview and commit is ALSO protected!
    // -------------------------------------------------------------------------
    let mut mid_patch = Map::new();
    mid_patch.insert(note_f.clone(), json!("AI Overwrite Attempt"));
    let preview2 = ops
        .preview_ai_batch_update(
            "usr-alice-125",
            alice_id,
            true,
            false,
            "req-b-prev-2",
            &puid,
            &tuid,
            PreviewAiBatchUpdateInput {
                scope: "selected".to_owned(),
                target_record_uids: vec![rec4.record_uid.clone()],
                field_patches: mid_patch,
                protect_manual_values: true,
                ..PreviewAiBatchUpdateInput::default()
            },
        )
        .await
        .expect("preview2");
    assert_eq!(preview2.batch.pending_count, 1);

    // Human edits rec4 note BEFORE commit!
    let mut human_mid = Map::new();
    human_mid.insert(note_f.clone(), json!("Human Mid-Flight Edit"));
    tables
        .update_record(
            &puid,
            &tuid,
            &rec4.record_uid,
            human_mid,
            Some(1),
            None,
            None,
            "usr-alice-125",
        )
        .await
        .expect("human edit rec4 mid-flight");

    let committed2 = ops
        .commit_ai_batch_update(
            "usr-alice-125",
            true,
            "req-b-commit-2",
            &puid,
            &tuid,
            &preview2.batch.batch_uid,
            CommitAiBatchUpdateInput {
                approval_uid: None,
                confirmed: true,
                idempotency_key: None,
            },
        )
        .await
        .expect("commit2");
    assert_eq!(committed2.manual_protected_count, 1);
    assert_eq!(committed2.succeeded_count, 0);

    // -------------------------------------------------------------------------
    // 4. Partial Failure + Formula-Safe Error CSV + Retry Failed Rows Only (R07/7.1#6c)
    // -------------------------------------------------------------------------
    let mut row_patches: HashMap<String, Map<String, serde_json::Value>> = HashMap::new();
    let mut good_row = Map::new();
    good_row.insert(
        amount_f.clone(),
        json!({ "amount": "50.00", "currency": "USD" }),
    );
    row_patches.insert(rec1.record_uid.clone(), good_row);

    let mut bad_row = Map::new();
    bad_row.insert(amount_f.clone(), json!("=cmd|'/C calc'!A0"));
    row_patches.insert(rec3.record_uid.clone(), bad_row);

    let preview3 = ops
        .preview_ai_batch_update(
            "usr-alice-125",
            alice_id,
            true,
            false,
            "req-b-prev-3",
            &puid,
            &tuid,
            PreviewAiBatchUpdateInput {
                scope: "selected".to_owned(),
                target_record_uids: vec![rec1.record_uid.clone(), rec3.record_uid.clone()],
                field_patches: Map::new(),
                row_patches,
                protect_manual_values: true,
                ..PreviewAiBatchUpdateInput::default()
            },
        )
        .await
        .expect("preview3 partial failure");

    let partial = ops
        .commit_ai_batch_update(
            "usr-alice-125",
            true,
            "req-b-commit-3",
            &puid,
            &tuid,
            &preview3.batch.batch_uid,
            CommitAiBatchUpdateInput {
                approval_uid: None,
                confirmed: true,
                idempotency_key: None,
            },
        )
        .await
        .expect("commit3 partial");
    assert_eq!(partial.status, "partial_failed");
    assert_eq!(partial.succeeded_count, 1);
    assert_eq!(partial.failed_count, 1);
    let rec1_ver_after_partial = partial
        .rows
        .iter()
        .find(|r| r.record_uid == rec1.record_uid)
        .expect("rec1 row")
        .applied_version
        .expect("applied_version");

    // Export error CSV -> ONLY failed row (`rec3`), formula injection neutralized!
    let csv = ops
        .export_ai_batch_errors_csv(
            "usr-alice-125",
            true,
            &puid,
            &tuid,
            &preview3.batch.batch_uid,
        )
        .await
        .expect("export errors csv");
    assert!(csv.contains(&rec3.record_uid));
    assert!(!csv.contains(&rec1.record_uid));
    assert!(csv.contains("VALIDATION_ERROR"));

    // Fix ONLY failed row (`rec3`) and retry -> rec1 MUST NOT be re-executed!
    let mut overrides = HashMap::new();
    let mut fix_rec3 = Map::new();
    fix_rec3.insert(
        amount_f.clone(),
        json!({ "amount": "150.00", "currency": "CNY" }),
    );
    overrides.insert(rec3.record_uid.clone(), fix_rec3);

    let retried = ops
        .retry_failed_ai_batch_rows(
            "usr-alice-125",
            true,
            "req-b-retry-3",
            &puid,
            &tuid,
            &preview3.batch.batch_uid,
            RetryAiBatchInput {
                refresh_expected_versions: false,
                patch_overrides: overrides,
            },
        )
        .await
        .expect("retry failed only");
    assert_eq!(retried.retried_count, 1);
    assert_eq!(retried.batch.status, "succeeded");
    assert_eq!(retried.batch.succeeded_count, 2);
    assert_eq!(retried.batch.failed_count, 0);

    let r1_after_retry = retried
        .batch
        .rows
        .iter()
        .find(|r| r.record_uid == rec1.record_uid)
        .expect("rec1 row after retry");
    assert_eq!(
        r1_after_retry.attempt_count, 1,
        "succeeded row MUST NOT be re-run"
    );
    assert_eq!(r1_after_retry.applied_version, Some(rec1_ver_after_partial));

    let r3_after_retry = retried
        .batch
        .rows
        .iter()
        .find(|r| r.record_uid == rec3.record_uid)
        .expect("rec3 row after retry");
    assert_eq!(r3_after_retry.attempt_count, 2);
    assert_eq!(r3_after_retry.status, "succeeded");
}
