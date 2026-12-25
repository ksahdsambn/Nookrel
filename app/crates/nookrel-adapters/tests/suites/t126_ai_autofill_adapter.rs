//! T126 Adapter Tests: AI Auto-Fill Columns (`ai_fill`) — Self-Loop Prevention,
//! Input Field Dependency Registration, Manual-Override Protection (`tbl_record_field_origins`),
//! Input-Version SHA-256 Deduplication (Zero Repeat Model Calls), Strict Output-Type
//! Validation (Never Writes Invalid Values), Daily/Monthly Quota Enforcement
//! (`AUTOFILL_QUOTA_EXCEEDED`), and Loop-Safe Write Provenance.

use nookrel_adapters::ai_autofill::{
    AiAutofillError, AiAutofillService, ConfigureAutofillInput, RunAutofillInput,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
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
    let dir = std::env::temp_dir().join(format!("nookrel-t126-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t126', 'T126 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
async fn t126_autofill_self_loop_dedup_manual_protection_type_validation_and_quota() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let autofill = AiAutofillService::new(pool.clone());

    let alice_id = seed_user(&pool, "usr-alice-126", "alice126", "root_admin").await;
    let now = wall_now_ms();
    let proj = projects
        .create_blank_project(
            alice_id,
            "usr-alice-126",
            "req-p126",
            CreateProjectInput {
                name: "T126 Autofill Project".to_owned(),
                description: "AI fill columns".to_owned(),
                icon: "sparkles".to_owned(),
                color: "#7c3aed".to_owned(),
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
            "Tickets",
            "Support tickets with AI priority score",
            Some(vec![
                CreateFieldInput {
                    name: "Summary".to_owned(),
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
                    name: "AI Priority Score".to_owned(),
                    field_type: "ai_fill".to_owned(),
                    description: "Auto-filled integer priority 1..100".to_owned(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-alice-126",
        )
        .await
        .expect("create table with ai_fill column");
    let tuid = tbl.table_uid.clone();
    let summary_f = tbl.fields[0].field_uid.clone();
    let ai_score_f = tbl.fields[1].field_uid.clone();

    // -------------------------------------------------------------------------
    // 1. Self-loop MUST be rejected (R07/7.5#2e)
    // -------------------------------------------------------------------------
    let loop_err = autofill
        .configure_autofill_field(
            "usr-alice-126",
            true,
            "req-loop",
            &puid,
            &tuid,
            &ai_score_f,
            ConfigureAutofillInput {
                input_field_uids: vec![summary_f.clone(), ai_score_f.clone()],
                prompt_template: "Score urgency".to_owned(),
                output_type: "integer".to_owned(),
                ..ConfigureAutofillInput::default()
            },
        )
        .await
        .expect_err("self-loop must fail");
    assert!(matches!(loop_err, AiAutofillError::SelfLoopForbidden(_)));

    // -------------------------------------------------------------------------
    // 2. Configure valid ai_fill rule & verify T145 dependency registration
    // -------------------------------------------------------------------------
    let cfg = autofill
        .configure_autofill_field(
            "usr-alice-126",
            true,
            "req-cfg-1",
            &puid,
            &tuid,
            &ai_score_f,
            ConfigureAutofillInput {
                input_field_uids: vec![summary_f.clone()],
                model_uid: Some("mdl-default".to_owned()),
                model_id: Some("gpt-4o-mini".to_owned()),
                prompt_template: "Assign integer urgency score 1..100".to_owned(),
                output_type: "integer".to_owned(),
                output_constraints: json!({ "min": 1, "max": 100 }),
                trigger_mode: "manual".to_owned(),
                overwrite_scope: "empty_only".to_owned(),
                protect_manual_values: true,
                daily_call_limit: 5,
                monthly_call_limit: 50,
                enabled: true,
            },
        )
        .await
        .expect("configure autofill");
    assert_eq!(cfg.output_type, "integer");
    assert_eq!(cfg.daily_call_limit, 5);

    let dep_cnt: i64 = pool
        .read({
            let c_uid = cfg.config_uid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM tbl_field_dependencies WHERE consumer_kind = 'automation' AND consumer_uid = ?1",
                    params![c_uid],
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("check field dep");
    assert_eq!(dep_cnt, 1, "input field dependency registered for T145");

    // Seed 2 records with empty AI Priority Score.
    let mut v1 = Map::new();
    v1.insert(summary_f.clone(), json!("Production database outage"));
    let rec1 = tables
        .create_record(&puid, &tuid, v1, None, "usr-alice-126")
        .await
        .expect("rec1");

    let mut v2 = Map::new();
    v2.insert(summary_f.clone(), json!("Minor typo on footer"));
    let rec2 = tables
        .create_record(&puid, &tuid, v2, None, "usr-alice-126")
        .await
        .expect("rec2");

    // -------------------------------------------------------------------------
    // 3. First Run -> fills both empty cells with valid integers + provenance
    // -------------------------------------------------------------------------
    let run1 = autofill
        .run_autofill(
            "usr-alice-126",
            true,
            "req-run-1",
            &puid,
            &tuid,
            &ai_score_f,
            RunAutofillInput::default(),
        )
        .await
        .expect("run 1");
    assert_eq!(run1.model_calls_made, 2);
    assert_eq!(run1.succeeded_count, 2);
    assert!(run1.trigger_suppression_token.starts_with("ai_autofill:"));

    // -------------------------------------------------------------------------
    // 4. Repeat Run on unchanged inputs -> `skipped_dedup` with ZERO model calls!
    // -------------------------------------------------------------------------
    let run2 = autofill
        .run_autofill(
            "usr-alice-126",
            true,
            "req-run-2",
            &puid,
            &tuid,
            &ai_score_f,
            RunAutofillInput::default(),
        )
        .await
        .expect("run 2 dedup");
    assert_eq!(
        run2.model_calls_made, 0,
        "unchanged input MUST skip with 0 model calls"
    );
    assert_eq!(run2.skipped_dedup_count, 2);

    // -------------------------------------------------------------------------
    // 5. Manual Override Protection (`R07/7.5#2b`)
    // -------------------------------------------------------------------------
    let mut manual_val = Map::new();
    manual_val.insert(ai_score_f.clone(), json!(99));
    tables
        .update_record(
            &puid,
            &tuid,
            &rec1.record_uid,
            manual_val,
            Some(2),
            None,
            None,
            "usr-alice-126",
        )
        .await
        .expect("human override rec1 score to 99");

    let run3 = autofill
        .run_autofill(
            "usr-alice-126",
            true,
            "req-run-3",
            &puid,
            &tuid,
            &ai_score_f,
            RunAutofillInput {
                record_uids: vec![rec1.record_uid.clone()],
                mode: "regenerate".to_owned(),
                ..RunAutofillInput::default()
            },
        )
        .await
        .expect("run 3 manual protected");
    assert_eq!(run3.model_calls_made, 0);
    assert_eq!(run3.skipped_manual_count, 1);

    // Verify rec1 still holds manual value 99!
    let recs_now = tables
        .list_records(&puid, &tuid, None, None, None, "usr-alice-126")
        .await
        .expect("list records");
    let r1_val = recs_now
        .records
        .iter()
        .find(|r| r.record_uid == rec1.record_uid)
        .expect("rec1")
        .values
        .get(&ai_score_f)
        .cloned();
    assert_eq!(r1_val, Some(json!(99)));

    // -------------------------------------------------------------------------
    // 6. Strict Output-Type Validation (`R07/7.5#2d`): invalid output NOT written!
    // -------------------------------------------------------------------------
    let r2_before = recs_now
        .records
        .iter()
        .find(|r| r.record_uid == rec2.record_uid)
        .expect("rec2")
        .values
        .get(&ai_score_f)
        .cloned();
    let mut bad_mock = HashMap::new();
    bad_mock.insert(rec2.record_uid.clone(), json!("not-an-integer"));
    let run4 = autofill
        .run_autofill(
            "usr-alice-126",
            true,
            "req-run-4-bad",
            &puid,
            &tuid,
            &ai_score_f,
            RunAutofillInput {
                record_uids: vec![rec2.record_uid.clone()],
                mode: "regenerate".to_owned(),
                mock_outputs: bad_mock,
                ..RunAutofillInput::default()
            },
        )
        .await
        .expect("run 4 invalid output");
    assert_eq!(run4.failed_count, 1);
    assert_eq!(run4.succeeded_count, 0);
    assert!(!run4.cells[0].failure_reason.is_empty());

    let recs_after_bad = tables
        .list_records(&puid, &tuid, None, None, None, "usr-alice-126")
        .await
        .expect("list after bad");
    let r2_after = recs_after_bad
        .records
        .iter()
        .find(|r| r.record_uid == rec2.record_uid)
        .expect("rec2")
        .values
        .get(&ai_score_f)
        .cloned();
    assert_eq!(
        r2_after, r2_before,
        "invalid output MUST NOT overwrite tbl_records!"
    );

    // -------------------------------------------------------------------------
    // 7. Quota Cap Enforcement (`429 AUTOFILL_QUOTA_EXCEEDED`, zero model calls!)
    // -------------------------------------------------------------------------
    // So far: 2 calls in run1 + 1 call in run4 = 3 calls used today. Lower daily_call_limit to 3!
    autofill
        .configure_autofill_field(
            "usr-alice-126",
            true,
            "req-cfg-quota",
            &puid,
            &tuid,
            &ai_score_f,
            ConfigureAutofillInput {
                input_field_uids: vec![summary_f.clone()],
                model_uid: Some("mdl-default".to_owned()),
                model_id: Some("gpt-4o-mini".to_owned()),
                prompt_template: "Assign integer urgency score 1..100".to_owned(),
                output_type: "integer".to_owned(),
                output_constraints: json!({ "min": 1, "max": 100 }),
                trigger_mode: "manual".to_owned(),
                overwrite_scope: "empty_only".to_owned(),
                protect_manual_values: true,
                daily_call_limit: 3,
                monthly_call_limit: 50,
                enabled: true,
            },
        )
        .await
        .expect("tighten daily quota");

    let mut v3 = Map::new();
    v3.insert(summary_f.clone(), json!("New billing ticket"));
    let rec3 = tables
        .create_record(&puid, &tuid, v3, None, "usr-alice-126")
        .await
        .expect("rec3");

    let quota_err = autofill
        .run_autofill(
            "usr-alice-126",
            true,
            "req-run-quota",
            &puid,
            &tuid,
            &ai_score_f,
            RunAutofillInput {
                record_uids: vec![rec3.record_uid.clone()],
                ..RunAutofillInput::default()
            },
        )
        .await
        .expect_err("over-quota must be blocked");
    assert!(matches!(quota_err, AiAutofillError::QuotaExceeded { .. }));

    let states = autofill
        .list_autofill_states("usr-alice-126", true, &puid, &tuid, &ai_score_f)
        .await
        .expect("list autofill states");
    assert_eq!(states.total, 3);
    let r3_state = states
        .items
        .iter()
        .find(|s| s.record_uid == rec3.record_uid)
        .expect("rec3 state");
    assert_eq!(r3_state.status, "blocked_quota");
    assert_eq!(r3_state.failure_reason, "AUTOFILL_QUOTA_EXCEEDED");
}
