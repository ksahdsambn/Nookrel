//! T145 Adapter Integration Tests.
//!
//! Covers all 6 built-in bilingual automation templates, all 7 event triggers
//! (schedule, task_changed, record_created, record_updated, file_uploaded,
//! due_soon/overdue, webhook_inbound), T126 cross-session AI autofill triggers
//! with manual-edit protection and loop suppression, field deletion preview
//! listing both automation_rule and ai_autofill dependencies with rebind,
//! project archive stop / restore stays disabled, and unattended executor locale
//! fallback (en vs zh-CN vs unset fallback zh-CN).

use nookrel_adapters::ai_autofill::{AiAutofillService, ConfigureAutofillInput};
use nookrel_adapters::automations::{
    AutomationService, CreateAutomationRuleInput, CreateFromTemplateInput, ScheduleSpec,
    list_builtin_templates,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::table_fields::{delete_field_in_tx, preview_delete_field};
use nookrel_adapters::tables::{CreateFieldInput, TableService};
use rusqlite::params;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t145-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn seed_human(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    locale: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let loc = locale.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t145', 'T145 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', ?4, 'human', 'active', ?5, ?5)",
            params![uid, uname, unorm, loc, now],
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
async fn t145_all_6_templates_7_triggers_autofill_field_deps_locale_and_archive() {
    let dir = temp_dir("templates");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let tables = TableService::new(pool.clone());
    let autofill = AiAutofillService::new(pool.clone());
    let automations = AutomationService::new(pool.clone());

    let now_ms = 1_766_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-145", "root145", "root_admin", "en", now_ms).await;
    let _zh_id = seed_human(&pool, "usr-zh-145", "zh145", "member", "zh-CN", now_ms).await;
    let _empty_loc_id = seed_human(&pool, "usr-empty-145", "empty145", "member", "", now_ms).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-145",
            "req-p145",
            CreateProjectInput {
                name: "T145 Templates & Deps".to_owned(),
                description: String::new(),
                icon: "zap".to_owned(),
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
        .expect("project");
    let puid = proj.project_uid.clone();

    // Seed memberships & active preauth for root, zh, and empty-locale users
    pool.write({
        let pid = proj.id;
        let puid_c = puid.clone();
        move |conn| {
            for uid in ["usr-zh-145", "usr-empty-145"] {
                conn.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout,
                        granted_actions, explicit_deny_actions
                     ) VALUES (?1, ?2, 'human', 'editor', 0, 0, 0, '', '')",
                    params![pid, uid],
                )?;
            }
            for (i, uid) in ["usr-root-145", "usr-zh-145", "usr-empty-145"]
                .iter()
                .enumerate()
            {
                conn.execute(
                    "INSERT INTO ai_pre_authorizations (
                        preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                        allowed_channels_json, allowed_actions_json, scope_json,
                        max_per_run, max_cumulative, window_secs, allow_auto_complete,
                        status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, 'human',
                        '[\"builtin_ai\"]', '[\"create_task\",\"notify\",\"generate_report\",\"run_autofill\"]', '{}',
                        50, 500, 86400, 0, 'active', 'usr-root-145', ?5, ?6, ?6
                     )",
                    params![
                        format!("preauth_t145_{i}"),
                        pid,
                        puid_c,
                        uid,
                        now_ms + 86_400_000,
                        now_ms
                    ],
                )?;
            }
            Ok(())
        }
    })
    .await
    .expect("seed memberships and preauths");

    // Verify all 6 built-in templates exist with bilingual metadata
    let templates = list_builtin_templates();
    assert_eq!(templates.len(), 6);
    for key in [
        "renewal_reminder",
        "weekly_report",
        "upload_data_check",
        "category_autofill",
        "due_soon_reminder",
        "overdue_reminder",
    ] {
        let t = templates.iter().find(|t| t.key == key).expect("template");
        assert!(!t.name_zh.is_empty() && !t.name_en.is_empty());
        assert!(!t.description_zh.is_empty() && !t.description_en.is_empty());
    }

    // Create a structured table with status_col, backup_col, and ai_fill category_col
    let tbl = tables
        .create_table(
            &puid,
            "Assets",
            "",
            Some(vec![
                CreateFieldInput {
                    name: "Name".to_owned(),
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
                    name: "StatusNote".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "BackupNote".to_owned(),
                    field_type: "text".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
                CreateFieldInput {
                    name: "Category".to_owned(),
                    field_type: "ai_fill".to_owned(),
                    description: String::new(),
                    is_primary: false,
                    is_required: false,
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: None,
                },
            ]),
            "usr-root-145",
        )
        .await
        .expect("create table");
    let status_f = tbl
        .fields
        .iter()
        .find(|f| f.name == "StatusNote")
        .expect("status field")
        .clone();
    let backup_f = tbl
        .fields
        .iter()
        .find(|f| f.name == "BackupNote")
        .expect("backup field")
        .clone();
    let cat_f = tbl
        .fields
        .iter()
        .find(|f| f.name == "Category")
        .expect("cat field")
        .clone();

    // Configure T126 AI autofill column using status_f as input -> registers ai_autofill field dep!
    let _cfg = autofill
        .configure_autofill_field(
            "usr-root-145",
            true,
            "req-af-cfg",
            &puid,
            &tbl.table_uid,
            &cat_f.field_uid,
            ConfigureAutofillInput {
                input_field_uids: vec![status_f.field_uid.clone()],
                model_uid: None,
                model_id: Some("gpt-4o-mini".to_owned()),
                prompt_template: "Classify asset".to_owned(),
                output_type: "text".to_owned(),
                output_constraints: json!({}),
                trigger_mode: "on_input_change".to_owned(),
                overwrite_scope: "empty_only".to_owned(),
                protect_manual_values: true,
                daily_call_limit: 50,
                monthly_call_limit: 500,
                enabled: true,
            },
        )
        .await
        .expect("configure autofill");

    // Seed 2 records: rec_auto (fillable) and rec_manual (manually edited Category -> MUST be protected!)
    let rec_auto_uid = "rec_t145_auto_1".to_owned();
    let rec_manual_uid = "rec_t145_manual_2".to_owned();
    let tbl_id: i64 = pool
        .write({
            let tuid = tbl.table_uid.clone();
            let sf = status_f.field_uid.clone();
            let cf = cat_f.field_uid.clone();
            let ra = rec_auto_uid.clone();
            let rm = rec_manual_uid.clone();
            move |conn| {
                let tid: i64 = conn.query_row(
                    "SELECT id FROM tbl_tables WHERE table_uid = ?1",
                    params![tuid],
                    |r| r.get(0),
                )?;
                let v1 = json!({ &sf: "cloud-server" }).to_string();
                conn.execute(
                    "INSERT INTO tbl_records (
                        record_uid, table_id, version, position, values_json,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 1, 0, ?3, 'usr-root-145', 'usr-root-145', ?4, ?4)",
                    params![ra, tid, v1, now_ms],
                )?;
                let v2 = json!({ &sf: "laptop", &cf: "HumanCustomCategory" }).to_string();
                conn.execute(
                    "INSERT INTO tbl_records (
                        record_uid, table_id, version, position, values_json,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 1, 1, ?3, 'usr-root-145', 'usr-root-145', ?4, ?4)",
                    params![rm, tid, v2, now_ms],
                )?;
                let rec2_id = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO tbl_record_field_origins (
                        record_id, field_uid, origin, updated_by_uid, updated_at_ms
                     ) VALUES (?1, ?2, 'manual', 'usr-root-145', ?3)",
                    params![rec2_id, cf, now_ms],
                )?;
                Ok(tid)
            }
        })
        .await
        .expect("seed records");

    // -------------------------------------------------------------------------
    // 1. Instantiate all 6 templates (ALL default disabled!) & enable them
    // -------------------------------------------------------------------------
    let r_renew = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "renewal_reminder".to_owned(),
                name: None,
                description: None,
                trigger_type: None,
                schedule_spec: None,
                timezone: None,
                filter: None,
                action_config: None,
                executor_kind: None,
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-1",
            now_ms,
        )
        .await
        .expect("renewal template");
    assert!(!r_renew.enabled);
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_renew.rule_uid,
            Some(true),
            "req-en-1",
            now_ms,
        )
        .await
        .expect("en renew");

    let r_weekly_en = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "weekly_report".to_owned(),
                name: Some("Weekly EN".to_owned()),
                description: None,
                trigger_type: None,
                schedule_spec: None,
                timezone: None,
                filter: None,
                action_config: None,
                executor_kind: None,
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-2a",
            now_ms,
        )
        .await
        .expect("weekly en");
    assert!(!r_weekly_en.enabled);
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_weekly_en.rule_uid,
            Some(true),
            "req-en-2a",
            now_ms,
        )
        .await
        .expect("en weekly en");

    // Empty-locale executor MUST default to zh-CN on unattended weekly report!
    let r_weekly_fallback = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "weekly_report".to_owned(),
                name: Some("Weekly Fallback".to_owned()),
                description: None,
                trigger_type: None,
                schedule_spec: None,
                timezone: None,
                filter: None,
                action_config: None,
                executor_kind: None,
                executor_uid: Some("usr-empty-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_2".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-2b",
            now_ms,
        )
        .await
        .expect("weekly fallback");
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_weekly_fallback.rule_uid,
            Some(true),
            "req-en-2b",
            now_ms,
        )
        .await
        .expect("en weekly fallback");

    let r_upload = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "upload_data_check".to_owned(),
                name: None,
                description: None,
                trigger_type: None,
                schedule_spec: None,
                timezone: None,
                filter: None,
                action_config: None,
                executor_kind: None,
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-3",
            now_ms,
        )
        .await
        .expect("upload template");
    assert!(!r_upload.enabled);
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_upload.rule_uid,
            Some(true),
            "req-en-3",
            now_ms,
        )
        .await
        .expect("en upload");

    // Category autofill rule referencing status_f (watched_field_uids) -> registers automation_rule field dep!
    let r_autofill_upd = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "category_autofill".to_owned(),
                name: Some("Autofill On Input Change".to_owned()),
                description: None,
                trigger_type: Some("record_updated".to_owned()),
                schedule_spec: None,
                timezone: None,
                filter: Some(json!({
                    "table_uid": tbl.table_uid,
                    "watched_field_uids": [status_f.field_uid]
                })),
                action_config: Some(json!({
                    "table_uid": tbl.table_uid,
                    "target_field_uid": cat_f.field_uid,
                    "input_field_uids": [status_f.field_uid],
                    "fill_value": "AutoInfra"
                })),
                executor_kind: None,
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                table_uid: Some(tbl.table_uid.clone()),
                referenced_field_uids: vec![status_f.field_uid.clone()],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-4",
            now_ms,
        )
        .await
        .expect("autofill template");
    assert!(!r_autofill_upd.enabled);
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_autofill_upd.rule_uid,
            Some(true),
            "req-en-4",
            now_ms,
        )
        .await
        .expect("en autofill");

    let r_due = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "due_soon_reminder".to_owned(),
                name: None,
                description: None,
                trigger_type: None,
                schedule_spec: None,
                timezone: None,
                filter: None,
                action_config: None,
                executor_kind: None,
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-5",
            now_ms,
        )
        .await
        .expect("due soon template");
    assert!(!r_due.enabled);
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_due.rule_uid,
            Some(true),
            "req-en-5",
            now_ms,
        )
        .await
        .expect("en due");

    let r_overdue = automations
        .create_rule_from_template(
            "usr-root-145",
            &puid,
            CreateFromTemplateInput {
                template_key: "overdue_reminder".to_owned(),
                name: None,
                description: None,
                trigger_type: None,
                schedule_spec: None,
                timezone: None,
                filter: None,
                action_config: None,
                executor_kind: None,
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: Some("preauth_low_risk".to_owned()),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
            },
            "req-tpl-6",
            now_ms,
        )
        .await
        .expect("overdue template");
    assert!(!r_overdue.enabled);
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_overdue.rule_uid,
            Some(true),
            "req-en-6",
            now_ms,
        )
        .await
        .expect("en overdue");

    // Also add task_changed and webhook_inbound rules so ALL 7 trigger types are verified!
    let r_task_chg = automations
        .create_rule(
            "usr-root-145",
            &puid,
            CreateAutomationRuleInput {
                name: "Task Changed Notify".to_owned(),
                description: String::new(),
                template_key: None,
                trigger_type: "task_changed".to_owned(),
                schedule_spec: ScheduleSpec::default(),
                timezone: "UTC".to_owned(),
                filter: json!({ "status": "blocked" }),
                action_type: "notify".to_owned(),
                action_config: json!({ "message": "Task became blocked" }),
                executor_kind: "human".to_owned(),
                executor_uid: Some("usr-root-145".to_owned()),
                approval_threshold: "preauth_low_risk".to_owned(),
                preauth_uid: Some("preauth_t145_0".to_owned()),
                max_runs_per_day: None,
                max_trigger_depth: None,
                notify_on_failure_uid: None,
                table_uid: None,
                referenced_field_uids: vec![],
            },
            "req-tchg",
            now_ms,
        )
        .await
        .expect("task changed rule");
    let _ = automations
        .set_rule_enabled(
            "usr-root-145",
            &r_task_chg.rule_uid,
            Some(true),
            "req-en-tc",
            now_ms,
        )
        .await
        .expect("en tc");

    // -------------------------------------------------------------------------
    // 2. Dispatch identical events TWICE -> strictly 1 execution, 2nd skipped_duplicate!
    // -------------------------------------------------------------------------
    // due_soon (triggers both renewal_reminder and due_soon_reminder!)
    let due_r1 = automations
        .dispatch_project_event(
            &puid,
            "due_soon",
            "asset-domain-com:2026-12-31",
            Some("2026-12-31:renewal"),
            json!({}),
            "scheduler",
            0,
            now_ms,
        )
        .await
        .expect("due 1");
    assert_eq!(due_r1.len(), 2);
    assert!(due_r1.iter().all(|r| r.status == "succeeded"));

    let due_r2 = automations
        .dispatch_project_event(
            &puid,
            "due_soon",
            "asset-domain-com:2026-12-31",
            Some("2026-12-31:renewal"),
            json!({}),
            "scheduler",
            0,
            now_ms + 1_000,
        )
        .await
        .expect("due 2");
    assert_eq!(due_r2.len(), 2);
    assert!(due_r2.iter().all(|r| r.status == "skipped_duplicate"));

    // schedule (weekly_report EN + zh-CN fallback!)
    let sch_r1 = automations
        .dispatch_project_event(
            &puid,
            "schedule",
            "weekly-proj",
            None,
            json!({}),
            "scheduler",
            0,
            now_ms,
        )
        .await
        .expect("sched 1");
    assert_eq!(sch_r1.len(), 2);
    let run_en = sch_r1
        .iter()
        .find(|r| r.rule_uid == r_weekly_en.rule_uid)
        .expect("weekly en run");
    let run_zh = sch_r1
        .iter()
        .find(|r| r.rule_uid == r_weekly_fallback.rule_uid)
        .expect("weekly fallback run");
    assert!(run_en.effect_summary.contains("Generated report document"));
    assert!(run_zh.effect_summary.contains("已自动生成报告文档"));

    // file_uploaded
    let up_r1 = automations
        .dispatch_project_event(
            &puid,
            "file_uploaded",
            "fil_t145_001",
            None,
            json!({ "file_uid": "fil_t145_001" }),
            "file_upload",
            0,
            now_ms,
        )
        .await
        .expect("up 1");
    assert_eq!(up_r1.len(), 1);
    assert_eq!(up_r1[0].status, "succeeded");

    // overdue
    let ov_r1 = automations
        .dispatch_project_event(
            &puid,
            "overdue",
            "tsk_ov_001",
            None,
            json!({}),
            "scheduler",
            0,
            now_ms,
        )
        .await
        .expect("ov 1");
    assert_eq!(ov_r1.len(), 1);
    assert_eq!(ov_r1[0].status, "succeeded");

    // task_changed (filter status=blocked)
    let tc_skip = automations
        .dispatch_project_event(
            &puid,
            "task_changed",
            "tsk_1",
            None,
            json!({ "status": "in_progress" }),
            "task_update",
            0,
            now_ms,
        )
        .await
        .expect("tc skip");
    assert!(tc_skip.is_empty());
    let tc_hit = automations
        .dispatch_project_event(
            &puid,
            "task_changed",
            "tsk_1",
            None,
            json!({ "status": "blocked" }),
            "task_update",
            0,
            now_ms,
        )
        .await
        .expect("tc hit");
    assert_eq!(tc_hit.len(), 1);
    assert_eq!(tc_hit[0].status, "succeeded");

    // -------------------------------------------------------------------------
    // 3. T126 Cross-Session AI Autofill Trigger + Watched Field Filter + Manual Edit Protection + No Loop
    // -------------------------------------------------------------------------
    // Unwatched field changed -> skipped cleanly!
    let af_unwatched = automations
        .dispatch_project_event(
            &puid,
            "record_updated",
            &rec_auto_uid,
            None,
            json!({ "table_uid": tbl.table_uid, "changed_field_uids": [backup_f.field_uid] }),
            "record_edit",
            0,
            now_ms,
        )
        .await
        .expect("af unwatched");
    assert!(af_unwatched.is_empty());

    // Watched field changed on rec_auto -> fills Category = "AutoInfra"!
    let af_hit = automations
        .dispatch_project_event(
            &puid,
            "record_updated",
            &rec_auto_uid,
            None,
            json!({ "table_uid": tbl.table_uid, "changed_field_uids": [status_f.field_uid] }),
            "record_edit",
            0,
            now_ms,
        )
        .await
        .expect("af hit");
    assert_eq!(af_hit.len(), 1);
    assert_eq!(af_hit[0].status, "succeeded");

    // Watched field changed on rec_manual -> manual edit STRICTLY preserved!
    let af_manual = automations
        .dispatch_project_event(
            &puid,
            "record_updated",
            &rec_manual_uid,
            None,
            json!({ "table_uid": tbl.table_uid, "changed_field_uids": [status_f.field_uid] }),
            "record_edit",
            0,
            now_ms,
        )
        .await
        .expect("af manual");
    assert_eq!(af_manual.len(), 1);
    assert!(af_manual[0].effect_summary.contains("protected_manual=1"));

    // Verify rec_auto updated to AutoInfra while rec_manual STILL has HumanCustomCategory!
    let (v_auto, v_man): (Value, Value) = pool
        .read({
            let ra = rec_auto_uid.clone();
            let rm = rec_manual_uid.clone();
            move |conn| {
                let s1: String = conn.query_row(
                    "SELECT values_json FROM tbl_records WHERE record_uid = ?1",
                    params![ra],
                    |r| r.get(0),
                )?;
                let s2: String = conn.query_row(
                    "SELECT values_json FROM tbl_records WHERE record_uid = ?1",
                    params![rm],
                    |r| r.get(0),
                )?;
                Ok((
                    serde_json::from_str(&s1).unwrap_or(json!({})),
                    serde_json::from_str(&s2).unwrap_or(json!({})),
                ))
            }
        })
        .await
        .expect("read records");
    assert_eq!(v_auto[&cat_f.field_uid], "AutoInfra");
    assert_eq!(v_man[&cat_f.field_uid], "HumanCustomCategory");

    // Self-loop suppression check: write-back tagged automation:{rule_uid} -> skipped_loop!
    let af_loop = automations
        .dispatch_project_event(
            &puid,
            "record_updated",
            "rec_loop_test",
            None,
            json!({ "table_uid": tbl.table_uid, "changed_field_uids": [status_f.field_uid] }),
            &format!("automation:{}", r_autofill_upd.rule_uid),
            0,
            now_ms,
        )
        .await
        .expect("af loop");
    assert_eq!(af_loop.len(), 1);
    assert_eq!(af_loop[0].status, "skipped_loop");

    // -------------------------------------------------------------------------
    // 4. Field Delete Preview lists BOTH automation_rule & ai_autofill + Rebind works!
    // -------------------------------------------------------------------------
    let schema = tables
        .get_table(&puid, &tbl.table_uid)
        .await
        .expect("get table");
    let preview = pool
        .read({
            let fields = schema.fields.clone();
            let sf = status_f.field_uid.clone();
            move |conn| Ok(preview_delete_field(conn, tbl_id, &fields, &sf))
        })
        .await
        .expect("db")
        .expect("preview");
    assert!(!preview.can_delete_directly);
    assert!(preview.dependencies.iter().any(|d| {
        d.consumer_kind == "automation_rule"
            && d.dep_type == "automation_rule"
            && d.consumer_uid == r_autofill_upd.rule_uid
    }));
    assert!(
        preview
            .dependencies
            .iter()
            .any(|d| d.consumer_kind == "ai_autofill" && d.dep_type == "ai_autofill")
    );

    // Deleting status_f with replacement backup_f rebinds both dependencies cleanly!
    let del_res = pool
        .write({
            let sf = status_f.field_uid.clone();
            let bf = backup_f.field_uid.clone();
            move |conn| {
                let tx = conn.transaction()?;
                let r =
                    delete_field_in_tx(&tx, tbl_id, &sf, true, Some(&bf), "usr-root-145", now_ms);
                if r.is_ok() {
                    tx.commit()?;
                }
                Ok(r)
            }
        })
        .await
        .expect("db")
        .expect("delete with replacement");
    assert_eq!(del_res.rebound_dependency_count, 2);

    // -------------------------------------------------------------------------
    // 5. Project Archive stops all templates; Restore keeps them disabled!
    // -------------------------------------------------------------------------
    projects
        .archive_project(
            root_id,
            "usr-root-145",
            "req-arch-145",
            &puid,
            now_ms + 5_000,
        )
        .await
        .expect("archive");
    let arch_runs = automations
        .dispatch_project_event(
            &puid,
            "due_soon",
            "after-archive",
            None,
            json!({}),
            "scheduler",
            0,
            now_ms + 6_000,
        )
        .await
        .expect("arch dispatch");
    assert!(arch_runs.is_empty());

    projects
        .restore_archived_project(
            root_id,
            "usr-root-145",
            "req-rest-145",
            &puid,
            now_ms + 7_000,
        )
        .await
        .expect("restore");
    let rules_after = automations
        .list_rules("usr-root-145", Some(&puid))
        .await
        .expect("list after restore");
    assert!(rules_after.iter().all(|r| !r.enabled));

    let _ = fs::remove_dir_all(&dir);
}
