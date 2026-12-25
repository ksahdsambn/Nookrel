//! T144 Adapter Integration Tests.
//!
//! Covers DST-safe timezone scheduling (America/New_York fall-back and spring-forward,
//! Europe/London, Asia/Shanghai), default-disabled rule creation, zero-write simulation,
//! per-target cycle deduplication, 3-layer loop cutoff, unified approval threshold
//! (always_preview vs preauth_low_risk), daily quota with failure notifications,
//! live executor revocation cutoff, and project archive pause without auto-re-enable on restore.

use nookrel_adapters::automations::{
    AutomationService, CreateAutomationRuleInput, ExecuteTargetInput, ScheduleSpec,
    compute_cycle_key, compute_next_run_ms, local_wall_to_utc_secs,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use time::{Date, Month, PrimitiveDateTime, Time};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t144-adapter-{label}-{suffix}"));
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
             ) VALUES (1, 'team-t144', 'T144 Team', ?1, 'init-hash', 'rec-hash', 0)",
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

fn utc_ms(y: i32, m: Month, d: u8, hh: u8, mm: u8) -> i64 {
    let date = Date::from_calendar_date(y, m, d).expect("valid date");
    let t = Time::from_hms(hh, mm, 0).expect("valid time");
    PrimitiveDateTime::new(date, t)
        .assume_utc()
        .unix_timestamp()
        * 1_000
}

#[test]
fn t144_dst_fall_back_spring_forward_and_next_run_calculation() {
    let spec_0130 = ScheduleSpec {
        cadence: "daily".to_owned(),
        hour: 1,
        minute: 30,
        ..ScheduleSpec::default()
    };
    // 2026-11-01 fall-back in America/New_York:
    // 01:30 EDT = 05:30 UTC; 01:30 EST = 06:30 UTC -> MUST produce identical cycle_key!
    let edt_ms = utc_ms(2026, Month::November, 1, 5, 30);
    let est_ms = utc_ms(2026, Month::November, 1, 6, 30);
    let k_edt = compute_cycle_key(&spec_0130, "America/New_York", edt_ms);
    let k_est = compute_cycle_key(&spec_0130, "America/New_York", est_ms);
    assert_eq!(k_edt, "2026-11-01@01:30@America/New_York");
    assert_eq!(k_est, k_edt);

    // 2026-03-08 spring-forward gap in America/New_York (02:30 does not exist):
    // Maps cleanly forward to 03:00 EDT = 07:00 UTC!
    let spring_d = Date::from_calendar_date(2026, Month::March, 8).expect("spring date");
    let spring_resolved =
        local_wall_to_utc_secs("America/New_York", spring_d, 2, 30).expect("resolved");
    assert_eq!(spring_resolved * 1_000, utc_ms(2026, Month::March, 8, 7, 0));

    // Next run after 05:30 UTC on fall-back day advances to 2026-11-02 01:30 EST (= 06:30 UTC)!
    let next = compute_next_run_ms(&spec_0130, "America/New_York", edt_ms).expect("next run");
    assert_eq!(next, utc_ms(2026, Month::November, 2, 6, 30));

    // Europe/London fall-back 2026-10-25 01:30 BST (00:30 UTC) vs 01:30 GMT (01:30 UTC)
    let uk_bst = utc_ms(2026, Month::October, 25, 0, 30);
    let uk_gmt = utc_ms(2026, Month::October, 25, 1, 30);
    assert_eq!(
        compute_cycle_key(&spec_0130, "Europe/London", uk_bst),
        compute_cycle_key(&spec_0130, "Europe/London", uk_gmt)
    );
}

#[tokio::test]
async fn t144_default_disabled_simulation_dst_dedupe_loop_approval_quota_revocation_and_archive() {
    let dir = temp_dir("engine");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let projects = ProjectService::new(pool.clone());
    let automations = AutomationService::new(pool.clone());

    let now_ms = utc_ms(2026, Month::November, 1, 5, 0);
    let root_id = seed_human(&pool, "usr-root-144", "root144", "root_admin", "en", now_ms).await;
    let _ed_id = seed_human(&pool, "usr-ed-144", "ed144", "member", "en", now_ms).await;

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-144",
            "req-p144",
            CreateProjectInput {
                name: "T144 Automation Project".to_owned(),
                description: String::new(),
                icon: "zap".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "America/New_York".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("project");
    let puid = proj.project_uid.clone();

    // Seed editor membership + active human-granted pre-authorization for usr-ed-144
    pool.write({
        let pid = proj.id;
        let puid_c = puid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout,
                    granted_actions, explicit_deny_actions
                 ) VALUES (?1, 'usr-ed-144', 'human', 'editor', 0, 0, 0, '', '')",
                params![pid],
            )?;
            conn.execute(
                "INSERT INTO ai_pre_authorizations (
                    preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                    allowed_channels_json, allowed_actions_json, scope_json,
                    max_per_run, max_cumulative, window_secs, allow_auto_complete,
                    status, granted_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (
                    'preauth_t144_1', ?1, ?2, 'usr-ed-144', 'human',
                    '[\"builtin_ai\"]', '[\"create_task\",\"notify\"]', '{}',
                    10, 100, 86400, 0, 'active', 'usr-root-144', ?3, ?4, ?4
                 )",
                params![pid, puid_c, now_ms + 86_400_000, now_ms],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed editor and preauth");

    // 1. Default disabled rule + simulation zero writes & zero dedupe consumption
    let rule = automations
        .create_rule(
            "usr-root-144",
            &puid,
            CreateAutomationRuleInput {
                name: "Nightly DST Check".to_owned(),
                description: "Create daily task".to_owned(),
                template_key: None,
                trigger_type: "schedule".to_owned(),
                schedule_spec: ScheduleSpec {
                    cadence: "daily".to_owned(),
                    hour: 1,
                    minute: 30,
                    ..ScheduleSpec::default()
                },
                timezone: "America/New_York".to_owned(),
                filter: json!({}),
                action_type: "create_task".to_owned(),
                action_config: json!({ "title": "Inspect asset" }),
                executor_kind: "human".to_owned(),
                executor_uid: Some("usr-ed-144".to_owned()),
                approval_threshold: "preauth_low_risk".to_owned(),
                preauth_uid: Some("preauth_t144_1".to_owned()),
                max_runs_per_day: Some(2),
                max_trigger_depth: Some(3),
                notify_on_failure_uid: Some("usr-root-144".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
            },
            "req-create-r1",
            now_ms,
        )
        .await
        .expect("create rule");
    assert!(!rule.enabled);
    assert!(rule.next_run_at_ms.is_none());

    // Executing while disabled -> skipped_disabled
    let skip_dis = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("schedule".to_owned()),
                target_key: Some("asset-01".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-skip-dis",
            now_ms,
        )
        .await
        .expect("skip disabled");
    assert_eq!(skip_dis.status, "skipped_disabled");

    // Simulation -> status=simulated, is_dry_run=true, ZERO tasks & ZERO dedupe keys written!
    let sim = automations
        .simulate_rule("usr-root-144", &rule.rule_uid, Some("asset-01"), now_ms)
        .await
        .expect("simulate");
    assert_eq!(sim.status, "simulated");
    assert!(sim.is_dry_run);
    let (tasks_after_sim, dedupe_after_sim): (i64, i64) = pool
        .read(|conn| {
            let t: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?;
            let d: i64 =
                conn.query_row("SELECT COUNT(*) FROM automation_dedupe_keys", [], |r| {
                    r.get(0)
                })?;
            Ok((t, d))
        })
        .await
        .expect("counts after sim");
    assert_eq!(tasks_after_sim, 0);
    assert_eq!(dedupe_after_sim, 0);

    // 2. Enable -> DST fall-back 01:30 EDT vs 01:30 EST -> strictly 1 run for asset-01, 2nd target asset-02 succeeds!
    let enabled = automations
        .set_rule_enabled("usr-root-144", &rule.rule_uid, Some(true), "req-en", now_ms)
        .await
        .expect("enable");
    assert!(enabled.enabled);
    assert!(enabled.next_run_at_ms.is_some());

    let edt_ms = utc_ms(2026, Month::November, 1, 5, 30);
    let est_ms = utc_ms(2026, Month::November, 1, 6, 30);

    let r1 = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("schedule".to_owned()),
                target_key: Some("asset-01".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-edt",
            edt_ms,
        )
        .await
        .expect("run edt");
    assert_eq!(r1.status, "succeeded");
    assert!(r1.created_resource_uid.is_some());

    let r1_dup = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("schedule".to_owned()),
                target_key: Some("asset-01".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-est",
            est_ms,
        )
        .await
        .expect("run est dup");
    assert_eq!(r1_dup.status, "skipped_duplicate");
    assert_eq!(r1_dup.cycle_key, r1.cycle_key);

    // Distinct target asset-02 in the SAME cycle succeeds independently!
    let r2 = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("schedule".to_owned()),
                target_key: Some("asset-02".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-asset2",
            est_ms + 1_000,
        )
        .await
        .expect("run asset2");
    assert_eq!(r2.status, "succeeded");

    // 3. 3-Layer Loop Guard (self-origin source & max_trigger_depth)
    let self_loop = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("event".to_owned()),
                trigger_source: format!("automation:{}", rule.rule_uid),
                target_key: Some("asset-03".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-loop-self",
            est_ms + 2_000,
        )
        .await
        .expect("self loop");
    assert_eq!(self_loop.status, "skipped_loop");

    let depth_loop = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("event".to_owned()),
                trigger_source: "event:chain".to_owned(),
                trigger_depth: 3,
                target_key: Some("asset-03".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-loop-depth",
            est_ms + 3_000,
        )
        .await
        .expect("depth loop");
    assert_eq!(depth_loop.status, "skipped_loop");

    // 4. Daily Quota Exceeded (max_runs_per_day=2 already consumed by asset-01 & asset-02) + Failure Notification!
    let quota_hit = automations
        .execute_rule_for_target(
            &rule.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("event".to_owned()),
                target_key: Some("asset-03".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-quota",
            est_ms + 4_000,
        )
        .await
        .expect("quota hit");
    assert_eq!(quota_hit.status, "quota_exceeded");

    // 5. Approval threshold always_preview -> pending_approval (zero direct task write)
    let rule_prev = automations
        .create_rule(
            "usr-root-144",
            &puid,
            CreateAutomationRuleInput {
                name: "Preview Gate Rule".to_owned(),
                description: String::new(),
                template_key: None,
                trigger_type: "task_changed".to_owned(),
                schedule_spec: ScheduleSpec::default(),
                timezone: "UTC".to_owned(),
                filter: json!({}),
                action_type: "create_task".to_owned(),
                action_config: json!({ "title": "Needs Approval" }),
                executor_kind: "human".to_owned(),
                executor_uid: Some("usr-ed-144".to_owned()),
                approval_threshold: "always_preview".to_owned(),
                preauth_uid: None,
                max_runs_per_day: Some(10),
                max_trigger_depth: Some(3),
                notify_on_failure_uid: Some("usr-root-144".to_owned()),
                table_uid: None,
                referenced_field_uids: vec![],
            },
            "req-r-prev",
            est_ms + 5_000,
        )
        .await
        .expect("rule prev");
    let _ = automations
        .set_rule_enabled(
            "usr-root-144",
            &rule_prev.rule_uid,
            Some(true),
            "req-en-p",
            est_ms + 5_100,
        )
        .await
        .expect("en prev");
    let prev_run = automations
        .execute_rule_for_target(
            &rule_prev.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("event".to_owned()),
                target_key: Some("item-1".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-prev-run",
            est_ms + 5_200,
        )
        .await
        .expect("prev run");
    assert_eq!(prev_run.status, "pending_approval");

    // 6. Executor Revocation (downgrade usr-ed-144 to viewer) -> denied_revoked + automation_failed notification!
    pool.write({
        let pid = proj.id;
        move |conn| {
            conn.execute(
                "UPDATE project_memberships SET role = 'viewer'
                 WHERE project_id = ?1 AND subject_uid = 'usr-ed-144'",
                params![pid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("downgrade executor");
    let rev_run = automations
        .execute_rule_for_target(
            &rule_prev.rule_uid,
            ExecuteTargetInput {
                trigger_mode: Some("event".to_owned()),
                target_key: Some("item-2".to_owned()),
                ..ExecuteTargetInput::default()
            },
            "req-rev-run",
            est_ms + 6_000,
        )
        .await
        .expect("rev run");
    assert_eq!(rev_run.status, "denied_revoked");

    let fail_notifs: i64 = pool
        .read(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM notifications WHERE recipient_uid = 'usr-root-144' AND kind = 'automation_failed'",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("fail notifs");
    assert!(fail_notifs >= 2);

    // 7. Project Archive immediately pauses enabled rules; Restore MUST NOT auto-re-enable!
    projects
        .archive_project(root_id, "usr-root-144", "req-arch", &puid, est_ms + 7_000)
        .await
        .expect("archive");
    let rules_after_arch = automations
        .list_rules("usr-root-144", Some(&puid))
        .await
        .expect("rules arch");
    assert!(
        rules_after_arch
            .iter()
            .all(|r| !r.enabled && r.paused_by_archive)
    );

    projects
        .restore_archived_project(root_id, "usr-root-144", "req-rest", &puid, est_ms + 8_000)
        .await
        .expect("restore");
    let rules_after_restore = automations
        .list_rules("usr-root-144", Some(&puid))
        .await
        .expect("rules restore");
    assert!(rules_after_restore.iter().all(|r| !r.enabled));

    let _ = fs::remove_dir_all(&dir);
}
