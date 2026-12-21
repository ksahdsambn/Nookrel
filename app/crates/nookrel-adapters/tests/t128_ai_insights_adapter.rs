//! T128 Adapter Tests:
//! 1. Project Home AI Summary (strict single-project isolation, pinned sources,
//!    to-tasks & to-doc Change Plan previews).
//! 2. Progress Weekly Report (deterministic per-currency income/expense/net rollups,
//!    sensitive column redaction in omissions, `stale_recalculating` flag + last-valid
//!    formula value, criteria/source_versions) & Risk Analysis strictly read-only on
//!    `projects.health_status` & `tasks.status` + follow-up task Change Plan preview.
//! 3. Consolidated One-Shot 6-Resource Full-Workspace AI Planning (project + tasks +
//!    docs + structured tables + workbooks + Project Home layout), per-item cancel with
//!    dependency propagation, simulated partial failure + idempotent retry creating ZERO
//!    duplicates, and verified cross-resource links!

use nookrel_adapters::activity::{ActivityService, RecordActivityInput};
use nookrel_adapters::ai_change_plans::AiChangePlanService;
use nookrel_adapters::ai_insights::{
    AiInsightsError, AiInsightsService, CommitFullWorkspacePlanInput,
    PatchFullWorkspacePlanItemsInput, PreviewFullWorkspacePlanInput, RefreshHomeSummaryInput,
    RiskAnalysisInput, RisksToTasksInput, SummaryToDocInput, SummaryToTasksInput,
    WeeklyReportInput, WorkspaceItemToggle,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::progress::ProgressService;
use nookrel_adapters::projects::{CreateProjectInput, HomeModuleConfig, ProjectService};
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use nookrel_adapters::workbooks::WorkbookService;
use rusqlite::params;
use serde_json::{Map, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t128-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_760_000_000_000)
}

async fn seed_user(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    can_create_project: bool,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let tr = team_role.to_owned();
    let can_create = if can_create_project { 1i64 } else { 0i64 };
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t128', 'T128 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
             VALUES (?1, 1, ?2, ?3, ?4)",
            params![id, tr, can_create, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t128_home_summary_isolation_sources_and_preview_conversions() {
    let dir = temp_dir("home-summary");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let change_plans = AiChangePlanService::new(pool.clone());
    let progress = ProgressService::new(pool.clone());
    let workbooks = WorkbookService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let insights = AiInsightsService::new(
        pool.clone(),
        change_plans,
        progress,
        workbooks,
        activity.clone(),
    );

    let alice_id = seed_user(&pool, "usr-alice-128a", "alice128a", "root_admin", true).await;
    let _bob_id = seed_user(&pool, "usr-bob-128a", "bob128a", "member", false).await;

    let now = 1_760_500_000_000i64;
    let proj_a = projects
        .create_blank_project(
            alice_id,
            "usr-alice-128a",
            "req-pa-128",
            CreateProjectInput {
                name: "Project Alpha".to_owned(),
                description: "Alpha scope".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(alice_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj A");

    let proj_b = projects
        .create_blank_project(
            alice_id,
            "usr-alice-128a",
            "req-pb-128",
            CreateProjectInput {
                name: "Project Secret Beta".to_owned(),
                description: "Beta confidential".to_owned(),
                icon: "folder".to_owned(),
                color: "#16a34a".to_owned(),
                owner_user_id: Some(alice_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("create proj B");

    let pa_id = proj_a.id;
    let pb_id = proj_b.id;
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO tasks (
                task_uid, project_id, title, description, status, blocked_reason, priority,
                due_date, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
             ) VALUES (
                'tsk-alpha-blk', ?1, 'Alpha API blocker', 'Blocked on vendor', 'blocked',
                'Waiting for vendor cert', 'high', '2025-01-10', 'usr-alice-128a',
                'usr-alice-128a', ?2, ?2, 2
             )",
            params![pa_id, now],
        )?;
        conn.execute(
            "INSERT INTO tasks (
                task_uid, project_id, title, description, status, blocked_reason, priority,
                due_date, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
             ) VALUES (
                'tsk-beta-secret', ?1, 'Beta Confidential Secret Task', 'Do not leak', 'blocked',
                'Secret Beta Blocker', 'urgent', '2025-01-05', 'usr-alice-128a',
                'usr-alice-128a', ?2, ?2, 1
             )",
            params![pb_id, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed tasks");

    let _ = activity
        .record(RecordActivityInput {
            project_uid: proj_a.project_uid.clone(),
            actor_uid: "usr-alice-128a".to_owned(),
            actor_kind: "human".to_owned(),
            channel: "web".to_owned(),
            action: "task.updated".to_owned(),
            resource_type: "task".to_owned(),
            resource_uid: "tsk-alpha-blk".to_owned(),
            resource_version: 2,
            summary: "Alpha task marked blocked".to_owned(),
            batch_uid: None,
            batch_success_count: 0,
            batch_failed_count: 0,
            batch_items: Vec::new(),
        })
        .await
        .expect("record act A");

    let _ = activity
        .record(RecordActivityInput {
            project_uid: proj_b.project_uid.clone(),
            actor_uid: "usr-alice-128a".to_owned(),
            actor_kind: "human".to_owned(),
            channel: "web".to_owned(),
            action: "task.updated".to_owned(),
            resource_type: "task".to_owned(),
            resource_uid: "tsk-beta-secret".to_owned(),
            resource_version: 1,
            summary: "Beta Secret Activity".to_owned(),
            batch_uid: None,
            batch_success_count: 0,
            batch_failed_count: 0,
            batch_items: Vec::new(),
        })
        .await
        .expect("record act B");

    // Non-member Bob must be rejected with Forbidden!
    let err = insights
        .refresh_home_summary(
            "usr-bob-128a",
            false,
            "req-bob-denied",
            &proj_a.project_uid,
            RefreshHomeSummaryInput::default(),
        )
        .await
        .expect_err("non-member forbidden");
    assert!(matches!(err, AiInsightsError::Forbidden(_)));

    // Before first refresh, get_latest_home_summary returns None
    let before = insights
        .get_latest_home_summary("usr-alice-128a", true, &proj_a.project_uid)
        .await
        .expect("get latest");
    assert!(before.is_none());

    // Refresh home summary for Project Alpha
    let sum = insights
        .refresh_home_summary(
            "usr-alice-128a",
            true,
            "req-sum-a",
            &proj_a.project_uid,
            RefreshHomeSummaryInput {
                locale: Some("en".to_owned()),
                timezone: Some("UTC".to_owned()),
                due_soon_days: Some(3),
                as_of_ms: Some(now),
            },
        )
        .await
        .expect("refresh summary A");

    assert_eq!(sum.kind, "home_summary");
    assert_eq!(sum.project_uid, proj_a.project_uid);
    assert!(
        sum.source_versions.iter().any(|s| s.resource_kind == "task"
            && s.resource_uid == "tsk-alpha-blk"
            && s.version == 2)
    );
    // Zero cross-project leakage from Project Beta!
    let serialized = serde_json::to_string(&sum).expect("serialize");
    assert!(!serialized.contains("tsk-beta-secret"));
    assert!(!serialized.contains("Beta Confidential"));
    assert!(!serialized.contains("Beta Secret Activity"));

    let latest = insights
        .get_latest_home_summary("usr-alice-128a", true, &proj_a.project_uid)
        .await
        .expect("get latest after")
        .expect("summary exists");
    assert_eq!(latest.summary_uid, sum.summary_uid);

    // Convert summary -> tasks Change Plan preview (zero business writes)
    let task_prev = insights
        .summary_to_tasks_preview(
            "usr-alice-128a",
            true,
            "req-sum-tasks",
            &proj_a.project_uid,
            SummaryToTasksInput {
                summary_uid: Some(sum.summary_uid.clone()),
                suggestion_keys: Vec::new(),
                max_tasks: Some(5),
            },
        )
        .await
        .expect("summary to tasks preview");
    assert!(!task_prev.items.is_empty());
    assert_eq!(task_prev.items[0].resource_kind, "task");
    assert_eq!(task_prev.items[0].action_kind, "create");

    // Convert summary -> doc Change Plan preview (zero business writes)
    let doc_prev = insights
        .summary_to_doc_preview(
            "usr-alice-128a",
            true,
            "req-sum-doc",
            &proj_a.project_uid,
            SummaryToDocInput {
                summary_uid: Some(sum.summary_uid.clone()),
                title: Some("Alpha Summary Snapshot".to_owned()),
                folder_uid: None,
            },
        )
        .await
        .expect("summary to doc preview");
    assert_eq!(doc_prev.items.len(), 1);
    assert_eq!(doc_prev.items[0].resource_kind, "doc");
    assert_eq!(doc_prev.items[0].action_kind, "create");

    // Verify zero docs and still only 1 task in Project Alpha (previews never mutate business tables!)
    let (task_cnt, doc_cnt): (i64, i64) = pool
        .read(move |conn| {
            let tc: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tasks WHERE project_id = ?1",
                params![pa_id],
                |r| r.get(0),
            )?;
            let dc: i64 = conn.query_row(
                "SELECT COUNT(1) FROM doc_documents WHERE project_id = ?1",
                params![pa_id],
                |r| r.get(0),
            )?;
            Ok((tc, dc))
        })
        .await
        .expect("count check");
    assert_eq!(task_cnt, 1);
    assert_eq!(doc_cnt, 0);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t128_progress_weekly_report_financial_rollup_stale_formula_and_readonly_risk_analysis() {
    let dir = temp_dir("weekly-risk");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let change_plans = AiChangePlanService::new(pool.clone());
    let progress = ProgressService::new(pool.clone());
    let workbooks = WorkbookService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let insights =
        AiInsightsService::new(pool.clone(), change_plans, progress, workbooks, activity);

    let alice_id = seed_user(&pool, "usr-alice-128b", "alice128b", "root_admin", true).await;
    let now = 1_760_600_000_000i64;
    let proj = projects
        .create_blank_project(
            alice_id,
            "usr-alice-128b",
            "req-p128b",
            CreateProjectInput {
                name: "Finance Ops".to_owned(),
                description: "Income/Expense & Risk".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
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

    // Seed tasks: 1 done, 1 overdue, 1 unassigned urgent
    let pid = proj.id;
    pool.write(move |conn| {
        conn.execute(
            "UPDATE projects SET health_status = 'on_track' WHERE id = ?1",
            params![pid],
        )?;
        conn.execute(
            "INSERT INTO tasks (
                task_uid, project_id, title, description, status, priority, assignee_uid, assignee_kind,
                due_date, completed_at_ms, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
             ) VALUES
             ('tsk-done-1', ?1, 'Close Q3 books', '', 'done', 'medium', 'usr-alice-128b', 'human', '2026-01-01', ?2, 'usr-alice-128b', 'usr-alice-128b', ?2, ?2, 1),
             ('tsk-overdue-1', ?1, 'Reconcile invoice #42', '', 'in_progress', 'high', 'usr-alice-128b', 'human', '2025-01-15', NULL, 'usr-alice-128b', 'usr-alice-128b', ?2, ?2, 1),
             ('tsk-unassigned-1', ?1, 'Audit vendor contract', '', 'todo', 'urgent', NULL, NULL, NULL, NULL, 'usr-alice-128b', 'usr-alice-128b', ?2, ?2, 1)",
            params![pid, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed tasks");

    // Create income/expense structured table + sensitive column + stale formula cache row!
    let tbl = tables
        .create_table(
            &proj.project_uid,
            "Ledger",
            "Monthly income & expense",
            Some(vec![
                CreateFieldInput {
                    name: "Item".to_owned(),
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
                    name: "Flow Type".to_owned(),
                    field_type: "single_select".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({
                        "options": [
                            { "id": "opt_inc", "label": "Income", "color": "#16a34a" },
                            { "id": "opt_exp", "label": "Expense", "color": "#dc2626" }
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
                    config: Some(json!({ "default_currency": "CNY", "precision": 2 })),
                },
                CreateFieldInput {
                    name: "Secret Bonus Amount".to_owned(),
                    field_type: "currency".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: Some(json!({
                        "default_currency": "CNY",
                        "sensitive_policy": {
                            "enabled": true,
                            "allow_view_roles": ["project_admin", "root_admin"],
                            "allow_edit_roles": ["project_admin", "root_admin"],
                            "allow_model": false,
                            "allow_agent": false
                        }
                    })),
                },
            ]),
            "usr-alice-128b",
        )
        .await
        .expect("create table");

    let pf_uid = tbl.fields[0].field_uid.clone();
    let kind_f_uid = tbl.fields[1].field_uid.clone();
    let amt_f_uid = tbl.fields[2].field_uid.clone();
    let secret_f_uid = tbl.fields[3].field_uid.clone();

    let mut r1 = Map::new();
    r1.insert(pf_uid.clone(), json!("Client Retainer"));
    r1.insert(kind_f_uid.clone(), json!("opt_inc"));
    r1.insert(
        amt_f_uid.clone(),
        json!({ "amount": "1250.50", "currency": "CNY" }),
    );
    r1.insert(
        secret_f_uid.clone(),
        json!({ "amount": "99999.00", "currency": "CNY" }),
    );
    let rec1 = tables
        .create_record(
            &proj.project_uid,
            &tbl.table_uid,
            r1,
            None,
            "usr-alice-128b",
        )
        .await
        .expect("rec1");

    let mut r2 = Map::new();
    r2.insert(pf_uid.clone(), json!("Cloud Hosting"));
    r2.insert(kind_f_uid.clone(), json!("opt_exp"));
    r2.insert(
        amt_f_uid.clone(),
        json!({ "amount": "400.25", "currency": "CNY" }),
    );
    let _rec2 = tables
        .create_record(
            &proj.project_uid,
            &tbl.table_uid,
            r2,
            None,
            "usr-alice-128b",
        )
        .await
        .expect("rec2");

    let mut r3 = Map::new();
    r3.insert(pf_uid.clone(), json!("License Renewal"));
    r3.insert(kind_f_uid.clone(), json!("opt_inc"));
    r3.insert(
        amt_f_uid.clone(),
        json!({ "amount": "749.50", "currency": "CNY" }),
    );
    let _rec3 = tables
        .create_record(
            &proj.project_uid,
            &tbl.table_uid,
            r3,
            None,
            "usr-alice-128b",
        )
        .await
        .expect("rec3");

    // Inject a stale formula cell in `tbl_computed_cache` to verify `stale_recalculating = true`
    let tuid_c = tbl.table_uid.clone();
    let fuid_c = amt_f_uid.clone();
    let ruid_c = rec1.record_uid.clone();
    pool.write(move |conn| {
        let tid: i64 = conn.query_row(
            "SELECT id FROM tbl_tables WHERE table_uid = ?1",
            params![&tuid_c],
            |r| r.get(0),
        )?;
        let fid: i64 = conn.query_row(
            "SELECT id FROM tbl_fields WHERE field_uid = ?1",
            params![&fuid_c],
            |r| r.get(0),
        )?;
        let rid_rec: i64 = conn.query_row(
            "SELECT id FROM tbl_records WHERE record_uid = ?1",
            params![&ruid_c],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO tbl_computed_cache (
                project_id, table_id, field_id, field_uid, record_id, record_uid,
                recalc_seq, status, value_json, value_type, last_valid_value_json,
                last_valid_type, last_valid_at_ms, last_valid_seq, computed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 4, 'stale', 'null', 'null', '500', 'number', ?7, 3, ?7)",
            params![pid, tid, fid, &fuid_c, rid_rec, &ruid_c, now],
        )?;
        Ok(())
    })
    .await
    .expect("seed stale cache");

    // 1. Generate weekly report
    let wk = insights
        .generate_progress_weekly_report(
            "usr-alice-128b",
            true,
            "req-wk-1",
            &proj.project_uid,
            WeeklyReportInput {
                locale: Some("en".to_owned()),
                timezone: Some("UTC".to_owned()),
                due_soon_days: Some(3),
                as_of_ms: Some(now),
                table_uids: Vec::new(),
                include_financial_rollup: true,
                simulate_partial_failure: false,
            },
        )
        .await
        .expect("weekly report");

    assert_eq!(wk.kind, "weekly_report");
    assert!(
        wk.stale_recalculating,
        "must flag stale_recalculating when formula cache is stale"
    );
    assert!(
        wk.omissions
            .iter()
            .any(|o| o.contains("Secret Bonus Amount")),
        "sensitive column must be redacted and listed in omissions"
    );
    let cny = &wk.content["financial_totals"]["CNY"];
    assert_eq!(cny["income_total"].as_f64(), Some(2000.0));
    assert_eq!(cny["expense_total"].as_f64(), Some(400.25));
    assert_eq!(cny["net_total"].as_f64(), Some(1599.75));
    assert_eq!(cny["row_count"].as_u64(), Some(3));
    assert_eq!(
        wk.content["stale_formulas"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        1
    );

    // 2. Generate Risk Analysis — MUST NEVER overwrite manual `projects.health_status`!
    let risk = insights
        .generate_risk_analysis(
            "usr-alice-128b",
            true,
            "req-risk-1",
            &proj.project_uid,
            RiskAnalysisInput {
                locale: Some("en".to_owned()),
                timezone: Some("UTC".to_owned()),
                due_soon_days: Some(3),
                as_of_ms: Some(now),
            },
        )
        .await
        .expect("risk analysis");

    assert_eq!(risk.kind, "risk_analysis");
    assert_eq!(
        risk.content["health_status_modified"].as_bool(),
        Some(false)
    );
    assert_eq!(
        risk.content["current_manual_health_status"].as_str(),
        Some("on_track")
    );
    assert!(
        risk.content["risk_count"].as_u64().unwrap_or(0) >= 2,
        "must detect overdue + unassigned urgent + stale formula risks"
    );

    // Verify directly in SQLite that projects.health_status and task statuses are UNTOUCHED!
    let (live_health, overdue_status): (String, String) = pool
        .read(move |conn| {
            let h: String = conn.query_row(
                "SELECT health_status FROM projects WHERE id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let st: String = conn.query_row(
                "SELECT status FROM tasks WHERE task_uid = 'tsk-overdue-1'",
                [],
                |r| r.get(0),
            )?;
            Ok((h, st))
        })
        .await
        .expect("read live health");
    assert_eq!(live_health, "on_track");
    assert_eq!(overdue_status, "in_progress");

    // 3. Convert risks -> follow-up task Change Plan preview
    let fup = insights
        .risks_to_followup_tasks_preview(
            "usr-alice-128b",
            true,
            "req-risk-tasks",
            &proj.project_uid,
            RisksToTasksInput {
                summary_uid: Some(risk.summary_uid.clone()),
                risk_keys: Vec::new(),
                max_tasks: Some(5),
            },
        )
        .await
        .expect("risks to followup tasks");
    assert!(!fup.items.is_empty());
    assert_eq!(fup.items[0].resource_kind, "task");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn t128_full_workspace_plan_six_resources_cancel_and_idempotent_partial_failure_retry() {
    let dir = temp_dir("full-workspace");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let change_plans = AiChangePlanService::new(pool.clone());
    let progress = ProgressService::new(pool.clone());
    let workbooks = WorkbookService::new(pool.clone());
    let activity = ActivityService::new(pool.clone());
    let insights =
        AiInsightsService::new(pool.clone(), change_plans, progress, workbooks, activity);

    let _alice_id = seed_user(&pool, "usr-alice-128c", "alice128c", "root_admin", true).await;
    let _no_create_id = seed_user(&pool, "usr-denied-128c", "denied128c", "member", false).await;

    // Member without `can_create_project` is rejected on preview!
    let denied = insights
        .preview_full_workspace_plan(
            "usr-denied-128c",
            "req-denied-wp",
            PreviewFullWorkspacePlanInput {
                prompt: "Launch Q4 campaign with budget table and model".to_owned(),
                ..PreviewFullWorkspacePlanInput::default()
            },
            Some(1_760_700_000_000),
        )
        .await
        .expect_err("denied without can_create_project");
    assert!(matches!(denied, AiInsightsError::ProjectCreateForbidden(_)));

    // 1. Preview full 6-resource workspace plan (ZERO business writes!)
    let preview = insights
        .preview_full_workspace_plan(
            "usr-alice-128c",
            "req-wp-1",
            PreviewFullWorkspacePlanInput {
                prompt: "Build Q4 Product Launch workspace with tasks, charter doc, ledger table, and model workbook".to_owned(),
                project_name: Some("Q4 Launch Hub".to_owned()),
                locale: Some("en".to_owned()),
                idempotency_key: Some("idem-wp-128".to_owned()),
                ..PreviewFullWorkspacePlanInput::default()
            },
            Some(1_760_700_000_000),
        )
        .await
        .expect("preview full workspace");
    assert_eq!(preview.status, "preview");
    assert!(preview.valid_for_commit);
    assert!(!preview.lists_draft.is_empty());
    assert!(!preview.tasks_draft.is_empty());
    assert!(!preview.docs_draft.is_empty());
    assert!(!preview.tables_draft.is_empty());
    assert!(!preview.workbooks_draft.is_empty());
    assert!(!preview.modules_draft.is_empty());

    // Simulate partial failure mid-commit on `doc-1`, then retry with same idempotency_key -> ZERO duplicates!
    let partial = insights
        .commit_full_workspace_plan(
            "usr-alice-128c",
            true,
            "req-wp-commit-fail",
            &preview.workspace_plan_uid,
            CommitFullWorkspacePlanInput {
                idempotency_key: Some("idem-wp-128".to_owned()),
                confirmed: true,
                approval_uid: None,
                simulate_fail_item_key: Some("doc-1".to_owned()),
            },
            Some(1_760_700_010_000),
        )
        .await
        .expect("partial commit");
    assert_eq!(partial.status, "partial_failed");
    assert!(partial.created_project_uid.is_some());
    assert_eq!(partial.created_resources.tables_by_key.len(), 1);
    assert_eq!(partial.created_resources.workbooks_by_key.len(), 1);
    assert_eq!(partial.created_resources.docs_by_key.len(), 0);
    assert_eq!(
        partial.created_resources.failed_items,
        vec!["doc-1".to_owned()]
    );

    // Retry commit cleanly -> finishes ONLY remaining doc + doc_table_ref + home_layout with ZERO duplicates!
    let committed = insights
        .commit_full_workspace_plan(
            "usr-alice-128c",
            true,
            "req-wp-commit-retry",
            &preview.workspace_plan_uid,
            CommitFullWorkspacePlanInput {
                idempotency_key: Some("idem-wp-128".to_owned()),
                confirmed: true,
                approval_uid: None,
                simulate_fail_item_key: None,
            },
            Some(1_760_700_020_000),
        )
        .await
        .expect("retry commit");
    assert_eq!(committed.status, "committed");
    let created_puid = committed
        .created_project_uid
        .clone()
        .expect("created project uid");
    assert!(
        created_puid.starts_with("prj-"),
        "project_uid must use hyphen prefix `prj-` for SPA routing, got {created_puid}"
    );
    assert_eq!(committed.created_resources.docs_by_key.len(), 1);
    assert!(committed.created_resources.home_layout_applied);
    assert!(!committed.cross_links.is_empty());
    assert!(committed.cross_links.iter().all(|l| l.verified));

    // Verify `project_home_layouts.layout_json` deserializes as `Vec<HomeModuleConfig>`
    // with `ai_summary` and pinned table UIDs intact!
    let puid_layout = created_puid.clone();
    let layout_json_str: String = pool
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT l.layout_json FROM project_home_layouts l
                 JOIN projects p ON p.id = l.project_id
                 WHERE p.project_uid = ?1",
                params![&puid_layout],
                |r| r.get(0),
            )?)
        })
        .await
        .expect("read layout_json");
    let home_mods: Vec<HomeModuleConfig> = serde_json::from_str(&layout_json_str)
        .expect("layout_json must parse as Vec<HomeModuleConfig>");
    assert!(home_mods.iter().any(|m| m.kind == "ai_summary"));
    assert!(home_mods.iter().any(|m| m.pinned_table_uid.is_some()));

    // Third idempotent replay returns exact same UIDs without duplicating anything
    let replay = insights
        .commit_full_workspace_plan(
            "usr-alice-128c",
            true,
            "req-wp-commit-replay",
            &preview.workspace_plan_uid,
            CommitFullWorkspacePlanInput {
                idempotency_key: Some("idem-wp-128".to_owned()),
                confirmed: true,
                approval_uid: None,
                simulate_fail_item_key: None,
            },
            Some(1_760_700_030_000),
        )
        .await
        .expect("replay commit");
    assert_eq!(
        replay.created_project_uid.as_deref(),
        Some(created_puid.as_str())
    );

    // Verify exact counts in SQLite (ZERO duplicates across all 6 resource types!)
    struct WorkspaceCounts {
        proj_cnt: i64,
        list_cnt: i64,
        task_cnt: i64,
        tbl_cnt: i64,
        wb_cnt: i64,
        doc_cnt: i64,
        dref_cnt: i64,
        layout_cnt: i64,
    }
    let puid_check = created_puid.clone();
    let cnt = pool
        .read(move |conn| {
            let pid: i64 = conn.query_row(
                "SELECT id FROM projects WHERE project_uid = ?1",
                params![&puid_check],
                |r| r.get(0),
            )?;
            let proj_cnt: i64 =
                conn.query_row("SELECT COUNT(1) FROM projects", [], |r| r.get(0))?;
            let list_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM task_lists WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let task_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tasks WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let tbl_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tbl_tables WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let wb_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM wb_workbooks WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let doc_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM doc_documents WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let dref_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM doc_table_refs WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            let layout_cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM project_home_layouts WHERE project_id = ?1",
                params![pid],
                |r| r.get(0),
            )?;
            Ok(WorkspaceCounts {
                proj_cnt,
                list_cnt,
                task_cnt,
                tbl_cnt,
                wb_cnt,
                doc_cnt,
                dref_cnt,
                layout_cnt,
            })
        })
        .await
        .expect("count check");

    assert_eq!(cnt.proj_cnt, 1);
    assert_eq!(cnt.list_cnt, 2);
    assert_eq!(cnt.task_cnt, 2);
    assert_eq!(cnt.tbl_cnt, 1);
    assert_eq!(cnt.wb_cnt, 1);
    assert_eq!(cnt.doc_cnt, 1);
    assert_eq!(cnt.dref_cnt, 1);
    assert_eq!(cnt.layout_cnt, 1);

    // 2. Test per-item cancel (cancel workbook `wb-1`) -> excluded cleanly on commit & cascades to `mod-pinned-wb`!
    let preview2 = insights
        .preview_full_workspace_plan(
            "usr-alice-128c",
            "req-wp-2",
            PreviewFullWorkspacePlanInput {
                prompt: "Design Sprint without workbook".to_owned(),
                project_name: Some("Design Sprint".to_owned()),
                locale: Some("en".to_owned()),
                ..PreviewFullWorkspacePlanInput::default()
            },
            Some(1_760_700_040_000),
        )
        .await
        .expect("preview2");

    let patched = insights
        .patch_full_workspace_plan_items(
            "usr-alice-128c",
            true,
            "req-wp-2-patch",
            &preview2.workspace_plan_uid,
            PatchFullWorkspacePlanItemsInput {
                toggles: vec![WorkspaceItemToggle {
                    item_key: "wb-1".to_owned(),
                    selected: false,
                }],
            },
            Some(1_760_700_045_000),
        )
        .await
        .expect("patch cancel wb-1");
    assert!(patched.valid_for_commit);
    let wb_mod = patched
        .modules_draft
        .iter()
        .find(|m| m.item_key == "mod-pinned-wb")
        .expect("mod-pinned-wb");
    assert_eq!(wb_mod.item_status, "canceled_by_dependency");

    let committed2 = insights
        .commit_full_workspace_plan(
            "usr-alice-128c",
            true,
            "req-wp-2-commit",
            &preview2.workspace_plan_uid,
            CommitFullWorkspacePlanInput::default(),
            Some(1_760_700_050_000),
        )
        .await
        .expect("commit2");
    assert_eq!(committed2.status, "committed");
    assert_eq!(committed2.created_resources.workbooks_by_key.len(), 0);
    assert_eq!(committed2.created_resources.tables_by_key.len(), 1);
    assert_eq!(committed2.created_resources.docs_by_key.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}
