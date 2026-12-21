//! Automation Rules Engine: Schedule and Event Triggers, DST-Safe Timezone Cycle
//! Deduplication, 3-Layer Loop Cutoff, Live Executor Revocation Guard, Daily Quota,
//! Unified Approval Threshold, Dry-Run Simulation, Backfill, and Failure Notifications
//! (T144, PRD 11.4, 10.3 & 2.3#3).

use crate::agent_dispatch::sanitize_agent_process_summary;
use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use crate::table_fields::{register_field_dependency, unregister_consumer_dependencies};
use crate::webhooks::WebhookService;
use nookrel_domain::sha256_b64url;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use thiserror::Error;
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

pub const DEFAULT_MAX_RUNS_PER_DAY: i64 = 100;
pub const DEFAULT_MAX_TRIGGER_DEPTH: i64 = 3;

#[derive(Debug, Error)]
pub enum AutomationError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for AutomationError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for AutomationError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

// ============================================================================
// Public DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleSpec {
    #[serde(default = "default_cadence")]
    pub cadence: String,
    #[serde(default = "default_hour")]
    pub hour: u8,
    #[serde(default)]
    pub minute: u8,
    #[serde(default)]
    pub weekday: Option<u8>,
    #[serde(default)]
    pub day_of_month: Option<u8>,
    #[serde(default)]
    pub interval_hours: Option<i64>,
}

fn default_cadence() -> String {
    "daily".to_owned()
}

fn default_hour() -> u8 {
    9
}

impl Default for ScheduleSpec {
    fn default() -> Self {
        Self {
            cadence: default_cadence(),
            hour: default_hour(),
            minute: 0,
            weekday: None,
            day_of_month: None,
            interval_hours: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateAutomationRuleInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub template_key: Option<String>,
    pub trigger_type: String,
    #[serde(default)]
    pub schedule_spec: ScheduleSpec,
    #[serde(default = "default_tz")]
    pub timezone: String,
    #[serde(default)]
    pub filter: Value,
    pub action_type: String,
    #[serde(default)]
    pub action_config: Value,
    #[serde(default = "default_executor_kind")]
    pub executor_kind: String,
    #[serde(default)]
    pub executor_uid: Option<String>,
    #[serde(default = "default_approval_threshold")]
    pub approval_threshold: String,
    #[serde(default)]
    pub preauth_uid: Option<String>,
    #[serde(default)]
    pub max_runs_per_day: Option<i64>,
    #[serde(default)]
    pub max_trigger_depth: Option<i64>,
    #[serde(default)]
    pub notify_on_failure_uid: Option<String>,
    #[serde(default)]
    pub table_uid: Option<String>,
    #[serde(default)]
    pub referenced_field_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationTemplateSpec {
    pub key: String,
    pub name_zh: String,
    pub name_en: String,
    pub description_zh: String,
    pub description_en: String,
    pub trigger_type: String,
    pub action_type: String,
    pub default_schedule_spec: ScheduleSpec,
    pub default_filter: Value,
    pub default_action_config: Value,
    pub default_approval_threshold: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateFromTemplateInput {
    pub template_key: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub trigger_type: Option<String>,
    #[serde(default)]
    pub schedule_spec: Option<ScheduleSpec>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub action_config: Option<Value>,
    #[serde(default)]
    pub executor_kind: Option<String>,
    #[serde(default)]
    pub executor_uid: Option<String>,
    #[serde(default)]
    pub approval_threshold: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
    #[serde(default)]
    pub table_uid: Option<String>,
    #[serde(default)]
    pub referenced_field_uids: Vec<String>,
    #[serde(default)]
    pub max_runs_per_day: Option<i64>,
    #[serde(default)]
    pub max_trigger_depth: Option<i64>,
    #[serde(default)]
    pub notify_on_failure_uid: Option<String>,
}

/// Return the 6 built-in bilingual automation templates (T145, PRD 11.4#3).
pub fn list_builtin_templates() -> Vec<AutomationTemplateSpec> {
    vec![
        AutomationTemplateSpec {
            key: "renewal_reminder".to_owned(),
            name_zh: "续费提醒".to_owned(),
            name_en: "Renewal Reminder".to_owned(),
            description_zh: "在资产或订阅临期时自动创建续费提醒任务（按项目+资产+到期日唯一去重，绝不重复建任务）。".to_owned(),
            description_en: "Automatically create a renewal follow-up task when an asset or subscription approaches its due date (deduped per project+asset+due_date).".to_owned(),
            trigger_type: "due_soon".to_owned(),
            action_type: "create_task".to_owned(),
            default_schedule_spec: ScheduleSpec::default(),
            default_filter: json!({}),
            default_action_config: json!({
                "title": "Renewal Reminder",
                "dedupe_scope": "renewal"
            }),
            default_approval_threshold: "always_preview".to_owned(),
        },
        AutomationTemplateSpec {
            key: "weekly_report".to_owned(),
            name_zh: "周报生成".to_owned(),
            name_en: "Weekly Report Generation".to_owned(),
            description_zh: "每周按时自动生成带版本的项目进展周报文档，并遵循执行主体语言偏好。".to_owned(),
            description_en: "Generate a versioned weekly project progress report document on schedule honoring executor locale preference.".to_owned(),
            trigger_type: "schedule".to_owned(),
            action_type: "generate_report".to_owned(),
            default_schedule_spec: ScheduleSpec {
                cadence: "weekly".to_owned(),
                hour: 17,
                minute: 0,
                weekday: Some(5),
                day_of_month: None,
                interval_hours: None,
            },
            default_filter: json!({}),
            default_action_config: json!({ "report_kind": "weekly" }),
            default_approval_threshold: "always_preview".to_owned(),
        },
        AutomationTemplateSpec {
            key: "upload_data_check".to_owned(),
            name_zh: "上传后数据检查".to_owned(),
            name_en: "Post-Upload Data Check".to_owned(),
            description_zh: "文件上传后自动创建数据核验任务（按 file_uid 唯一去重）。".to_owned(),
            description_en: "Create a data-quality verification task whenever a new project file is uploaded (deduped by file_uid).".to_owned(),
            trigger_type: "file_uploaded".to_owned(),
            action_type: "create_task".to_owned(),
            default_schedule_spec: ScheduleSpec::default(),
            default_filter: json!({}),
            default_action_config: json!({ "title": "Post-Upload Data Check" }),
            default_approval_threshold: "always_preview".to_owned(),
        },
        AutomationTemplateSpec {
            key: "category_autofill".to_owned(),
            name_zh: "分类填充".to_owned(),
            name_en: "Category AI Autofill".to_owned(),
            description_zh: "记录新增、输入列变更或定时触发时自动执行分类 AI 填充，严格保护手工编辑值且绝不回环触发。".to_owned(),
            description_en: "Run category AI autofill on record creation, watched input field changes, or schedule while strictly protecting manually edited values and preventing self-loops.".to_owned(),
            trigger_type: "record_created".to_owned(),
            action_type: "run_autofill".to_owned(),
            default_schedule_spec: ScheduleSpec::default(),
            default_filter: json!({}),
            default_action_config: json!({ "fill_value": "Categorized" }),
            default_approval_threshold: "always_preview".to_owned(),
        },
        AutomationTemplateSpec {
            key: "due_soon_reminder".to_owned(),
            name_zh: "临期提醒".to_owned(),
            name_en: "Due-Soon Reminder".to_owned(),
            description_zh: "在任务或节点临近截止日期时发送站内临期提醒通知。".to_owned(),
            description_en: "Send an in-app reminder notification when a task or milestone is due soon.".to_owned(),
            trigger_type: "due_soon".to_owned(),
            action_type: "notify".to_owned(),
            default_schedule_spec: ScheduleSpec::default(),
            default_filter: json!({}),
            default_action_config: json!({ "message": "Task or milestone is due soon" }),
            default_approval_threshold: "always_preview".to_owned(),
        },
        AutomationTemplateSpec {
            key: "overdue_reminder".to_owned(),
            name_zh: "逾期提醒".to_owned(),
            name_en: "Overdue Reminder".to_owned(),
            description_zh: "在任务逾期未完成时自动发送站内逾期告警通知。".to_owned(),
            description_en: "Send an in-app overdue alert notification when an open task passes its due date.".to_owned(),
            trigger_type: "overdue".to_owned(),
            action_type: "notify".to_owned(),
            default_schedule_spec: ScheduleSpec::default(),
            default_filter: json!({}),
            default_action_config: json!({ "message": "Task is overdue and needs attention" }),
            default_approval_threshold: "always_preview".to_owned(),
        },
    ]
}

fn default_tz() -> String {
    "UTC".to_owned()
}

fn default_executor_kind() -> String {
    "human".to_owned()
}

fn default_approval_threshold() -> String {
    "always_preview".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationRuleRecord {
    pub rule_uid: String,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub template_key: Option<String>,
    pub enabled: bool,
    pub paused_by_archive: bool,
    pub trigger_type: String,
    pub schedule_spec: ScheduleSpec,
    pub timezone: String,
    pub filter: Value,
    pub action_type: String,
    pub action_config: Value,
    pub executor_kind: String,
    pub executor_uid: String,
    pub approval_threshold: String,
    pub preauth_uid: Option<String>,
    pub max_runs_per_day: i64,
    pub max_trigger_depth: i64,
    pub notify_on_failure_uid: Option<String>,
    pub next_run_at_ms: Option<i64>,
    pub last_run_at_ms: Option<i64>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationRunRecord {
    pub run_uid: String,
    pub rule_uid: String,
    pub project_uid: String,
    pub trigger_mode: String,
    pub trigger_source: String,
    pub trigger_depth: i64,
    pub cycle_key: String,
    pub target_key: String,
    pub dedupe_key: String,
    pub is_dry_run: bool,
    pub status: String,
    pub effect_summary: String,
    pub created_resource_uid: Option<String>,
    pub error_message: String,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExecuteTargetInput {
    #[serde(default)]
    pub trigger_mode: Option<String>,
    #[serde(default)]
    pub trigger_source: String,
    #[serde(default)]
    pub trigger_depth: i64,
    #[serde(default)]
    pub target_key: Option<String>,
    #[serde(default)]
    pub cycle_key_override: Option<String>,
    #[serde(default)]
    pub event_payload: Option<Value>,
}

// ============================================================================
// Pure-Rust DST-Safe Timezone & Schedule Helpers (using `time` crate only)
// ============================================================================

fn nth_sunday_of_month(year: i32, month: Month, nth: u8) -> Option<Date> {
    let first = Date::from_calendar_date(year, month, 1).ok()?;
    let dow = first.weekday().number_days_from_sunday(); // Sun=0..Sat=6
    let first_sun = 1 + ((7 - dow) % 7);
    let day = first_sun + 7 * (nth.saturating_sub(1));
    Date::from_calendar_date(year, month, day).ok()
}

fn last_sunday_of_month(year: i32, month: Month) -> Option<Date> {
    let days_in_month = match month {
        Month::March | Month::October => 31u8,
        _ => return None,
    };
    let last = Date::from_calendar_date(year, month, days_in_month).ok()?;
    let dow = last.weekday().number_days_from_sunday();
    let day = days_in_month - dow;
    Date::from_calendar_date(year, month, day).ok()
}

fn utc_secs_for(date: Date, hour: u8, minute: u8) -> Option<i64> {
    let t = Time::from_hms(hour, minute, 0).ok()?;
    Some(
        PrimitiveDateTime::new(date, t)
            .assume_utc()
            .unix_timestamp(),
    )
}

fn us_eastern_transitions_utc(year: i32) -> Option<(i64, i64)> {
    // 2nd Sunday of March 02:00 EST = 07:00 UTC; 1st Sunday of November 02:00 EDT = 06:00 UTC
    let spring_d = nth_sunday_of_month(year, Month::March, 2)?;
    let fall_d = nth_sunday_of_month(year, Month::November, 1)?;
    let spring_utc = utc_secs_for(spring_d, 7, 0)?;
    let fall_utc = utc_secs_for(fall_d, 6, 0)?;
    Some((spring_utc, fall_utc))
}

fn uk_london_transitions_utc(year: i32) -> Option<(i64, i64)> {
    // Last Sunday of March 01:00 UTC (GMT->BST); last Sunday of October 01:00 UTC (BST->GMT)
    let spring_d = last_sunday_of_month(year, Month::March)?;
    let fall_d = last_sunday_of_month(year, Month::October)?;
    let spring_utc = utc_secs_for(spring_d, 1, 0)?;
    let fall_utc = utc_secs_for(fall_d, 1, 0)?;
    Some((spring_utc, fall_utc))
}

fn parse_fixed_offset(tz: &str) -> Option<i32> {
    let s = tz.trim();
    if let Some(rest) = s.strip_prefix('+') {
        let mut parts = rest.split(':');
        let h: i32 = parts.next()?.parse().ok()?;
        let m: i32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        if (0..=14).contains(&h) && (0..=59).contains(&m) {
            return Some(h * 3600 + m * 60);
        }
    } else if let Some(rest) = s.strip_prefix('-') {
        let mut parts = rest.split(':');
        let h: i32 = parts.next()?.parse().ok()?;
        let m: i32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        if (0..=14).contains(&h) && (0..=59).contains(&m) {
            return Some(-(h * 3600 + m * 60));
        }
    }
    None
}

/// Compute UTC offset in seconds for `tz` at a given `utc_secs` (supports real US/EU DST rules).
pub fn tz_offset_secs_at_utc(tz: &str, utc_secs: i64) -> i32 {
    let dt_utc =
        OffsetDateTime::from_unix_timestamp(utc_secs).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let year = dt_utc.year();
    match tz.trim() {
        "" | "UTC" | "Etc/UTC" | "GMT" => 0,
        "Asia/Shanghai" | "Asia/Singapore" | "Asia/Hong_Kong" | "Asia/Taipei" => 8 * 3600,
        "Asia/Tokyo" | "Asia/Seoul" => 9 * 3600,
        "America/New_York" => {
            if let Some((spring_utc, fall_utc)) = us_eastern_transitions_utc(year) {
                if utc_secs >= spring_utc && utc_secs < fall_utc {
                    -4 * 3600 // EDT
                } else {
                    -5 * 3600 // EST
                }
            } else {
                -5 * 3600
            }
        }
        "Europe/London" => {
            if let Some((spring_utc, fall_utc)) = uk_london_transitions_utc(year) {
                if utc_secs >= spring_utc && utc_secs < fall_utc {
                    3600 // BST
                } else {
                    0 // GMT
                }
            } else {
                0
            }
        }
        other => parse_fixed_offset(other).unwrap_or(0),
    }
}

fn local_datetime_at(tz: &str, ts_ms: i64) -> OffsetDateTime {
    let utc_secs = ts_ms.div_euclid(1_000);
    let offset_secs = tz_offset_secs_at_utc(tz, utc_secs);
    let offset = UtcOffset::from_whole_seconds(offset_secs).unwrap_or(UtcOffset::UTC);
    OffsetDateTime::from_unix_timestamp(utc_secs)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .to_offset(offset)
}

/// Resolve local wall-clock `(date, hour, minute)` in `tz` to a deterministic UTC timestamp (secs).
///
/// - On fall-back repeated hour (e.g. `America/New_York` 2026-11-01 01:30 EDT & EST), resolves
///   to the FIRST (earlier daylight) occurrence so the schedule NEVER fires twice.
/// - On spring-forward non-existent gap (e.g. `America/New_York` 2026-03-08 02:30), maps
///   cleanly forward to the post-transition instant (`03:00 EDT` = `07:00 UTC`).
pub fn local_wall_to_utc_secs(tz: &str, date: Date, hour: u8, minute: u8) -> Option<i64> {
    let naive_secs = utc_secs_for(date, hour.min(23), minute.min(59))?;
    let trimmed = tz.trim();
    match trimmed {
        "America/New_York" => {
            let cand_edt = naive_secs + 4 * 3600;
            let cand_est = naive_secs + 5 * 3600;
            let edt_matches = tz_offset_secs_at_utc(trimmed, cand_edt) == -4 * 3600;
            let est_matches = tz_offset_secs_at_utc(trimmed, cand_est) == -5 * 3600;
            if edt_matches {
                // Covers both normal EDT AND first occurrence of fall-back repeated hour!
                Some(cand_edt)
            } else if est_matches {
                Some(cand_est)
            } else {
                // Spring-forward skipped hour: map cleanly forward to spring transition UTC instant!
                us_eastern_transitions_utc(date.year()).map(|(spring_utc, _)| spring_utc)
            }
        }
        "Europe/London" => {
            let cand_bst = naive_secs - 3600;
            let cand_gmt = naive_secs;
            let bst_matches = tz_offset_secs_at_utc(trimmed, cand_bst) == 3600;
            let gmt_matches = tz_offset_secs_at_utc(trimmed, cand_gmt) == 0;
            if bst_matches {
                Some(cand_bst)
            } else if gmt_matches {
                Some(cand_gmt)
            } else {
                uk_london_transitions_utc(date.year()).map(|(spring_utc, _)| spring_utc)
            }
        }
        _ => {
            let off = tz_offset_secs_at_utc(trimmed, naive_secs);
            Some(naive_secs - i64::from(off))
        }
    }
}

/// Deterministic DST-safe local cycle key.
///
/// During fall-back repeated hours (e.g. `2026-11-01 01:30 EDT` and `2026-11-01 01:30 EST`),
/// both UTC instants map to the EXACT SAME `cycle_key` (`2026-11-01@01:30@America/New_York`),
/// ensuring `automation_dedupe_keys` enforces strictly ONE execution per target per cycle.
pub fn compute_cycle_key(spec: &ScheduleSpec, tz: &str, ts_ms: i64) -> String {
    let tz_clean = if tz.trim().is_empty() {
        "UTC"
    } else {
        tz.trim()
    };
    let local = local_datetime_at(tz_clean, ts_ms);
    let h = spec.hour.min(23);
    let m = spec.minute.min(59);
    match spec.cadence.trim().to_ascii_lowercase().as_str() {
        "weekly" => {
            let (iso_y, iso_w, _) = local.to_iso_week_date();
            format!("{iso_y:04}-W{iso_w:02}@{h:02}:{m:02}@{tz_clean}")
        }
        "monthly" => {
            format!(
                "{:04}-{:02}@{h:02}:{m:02}@{tz_clean}",
                local.year(),
                u8::from(local.month())
            )
        }
        "interval_hours" => {
            let hours = spec.interval_hours.unwrap_or(1).clamp(1, 168);
            let bucket = ts_ms.div_euclid(1_000).div_euclid(hours * 3600);
            format!("interval:{hours}h:{bucket}")
        }
        _ => {
            format!(
                "{:04}-{:02}-{:02}@{h:02}:{m:02}@{tz_clean}",
                local.year(),
                u8::from(local.month()),
                local.day()
            )
        }
    }
}

fn days_in_month(year: i32, month: Month) -> u8 {
    match month {
        Month::January
        | Month::March
        | Month::May
        | Month::July
        | Month::August
        | Month::October
        | Month::December => 31,
        Month::April | Month::June | Month::September | Month::November => 30,
        Month::February => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if is_leap { 29 } else { 28 }
        }
    }
}

/// Compute the next strictly-future scheduled UTC timestamp in milliseconds after `after_ms`.
pub fn compute_next_run_ms(spec: &ScheduleSpec, tz: &str, after_ms: i64) -> Option<i64> {
    let tz_clean = if tz.trim().is_empty() {
        "UTC"
    } else {
        tz.trim()
    };
    let h = spec.hour.min(23);
    let m = spec.minute.min(59);
    match spec.cadence.trim().to_ascii_lowercase().as_str() {
        "interval_hours" => {
            let hours = spec.interval_hours.unwrap_or(1).clamp(1, 168);
            let step_ms = hours * 3_600_000;
            Some((after_ms.div_euclid(step_ms) + 1) * step_ms)
        }
        "weekly" => {
            let target_wd = spec.weekday.unwrap_or(1) % 7; // 0=Sun..6=Sat (7->0)
            let base_date = local_datetime_at(tz_clean, after_ms).date();
            for offset in -1..=14 {
                let d = base_date + Duration::days(offset);
                if d.weekday().number_days_from_sunday() == target_wd
                    && let Some(secs) = local_wall_to_utc_secs(tz_clean, d, h, m)
                {
                    let ms = secs * 1_000;
                    if ms > after_ms {
                        return Some(ms);
                    }
                }
            }
            None
        }
        "monthly" => {
            let dom = spec.day_of_month.unwrap_or(1).clamp(1, 31);
            let base_date = local_datetime_at(tz_clean, after_ms).date();
            let mut y = base_date.year();
            let mut mo = u8::from(base_date.month());
            for _ in 0..3 {
                if let Ok(month_enum) = Month::try_from(mo) {
                    let max_d = days_in_month(y, month_enum);
                    let day = dom.min(max_d);
                    if let Ok(d) = Date::from_calendar_date(y, month_enum, day)
                        && let Some(secs) = local_wall_to_utc_secs(tz_clean, d, h, m)
                    {
                        let ms = secs * 1_000;
                        if ms > after_ms {
                            return Some(ms);
                        }
                    }
                }
                mo += 1;
                if mo > 12 {
                    mo = 1;
                    y += 1;
                }
            }
            None
        }
        _ => {
            let base_date = local_datetime_at(tz_clean, after_ms).date();
            for offset in -1..=3 {
                let d = base_date + Duration::days(offset);
                if let Some(secs) = local_wall_to_utc_secs(tz_clean, d, h, m) {
                    let ms = secs * 1_000;
                    if ms > after_ms {
                        return Some(ms);
                    }
                }
            }
            None
        }
    }
}

// ============================================================================
// Internal Helpers
// ============================================================================

fn rand_hex(len: usize) -> Result<String, AutomationError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| AutomationError::Db(format!("CSPRNG failed: {e}")))?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(len * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

fn is_human_root_admin(conn: &Connection, user_uid: &str) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human'
               AND tm.role = 'root_admin'",
            params![user_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false))
}

fn require_project_admin_or_root(
    conn: &Connection,
    project_uid: &str,
    actor_uid: &str,
) -> Result<(i64, String, String), AutomationError> {
    let proj: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, project_uid, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            params![project_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((project_id, clean_puid, proj_status)) = proj else {
        return Err(AutomationError::NotFound(format!(
            "project '{project_uid}' not found"
        )));
    };
    if is_human_root_admin(conn, actor_uid)? {
        return Ok((project_id, clean_puid, proj_status));
    }
    let is_padmin: bool = conn
        .query_row(
            "SELECT 1
             FROM project_memberships pm
             JOIN users u ON u.user_uid = pm.subject_uid
             WHERE pm.project_id = ?1
               AND pm.subject_uid = ?2
               AND pm.subject_kind = 'human'
               AND pm.role = 'project_admin'
               AND u.account_kind = 'human'
               AND u.status = 'active'",
            params![project_id, actor_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !is_padmin {
        return Err(AutomationError::Forbidden(
            "project_admin or root_admin permission required".to_owned(),
        ));
    }
    Ok((project_id, clean_puid, proj_status))
}

fn parse_string_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return arr
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn action_required_category(action_type: &str) -> Option<&'static str> {
    match action_type {
        "create_task" => Some("tasks"),
        "generate_report" => Some("docs"),
        "update_record" | "run_autofill" => Some("tables"),
        _ => None,
    }
}

fn check_executor_live_auth(
    conn: &Connection,
    project_id: i64,
    executor_kind: &str,
    executor_uid: &str,
    action_type: &str,
) -> Result<(bool, String, String), rusqlite::Error> {
    // Returns (authorized, effective_locale, deny_reason)
    if executor_kind == "human" {
        let user_row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT account_kind, status, locale FROM users WHERE user_uid = ?1",
                params![executor_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((kind, status, locale)) = user_row else {
            return Ok((false, "zh-CN".to_owned(), "executor_not_found".to_owned()));
        };
        let eff_locale = if locale.trim().is_empty() {
            "zh-CN".to_owned()
        } else {
            locale
        };
        if kind != "human" || status != "active" {
            return Ok((false, eff_locale, "executor_inactive_or_revoked".to_owned()));
        }
        if is_human_root_admin(conn, executor_uid)? {
            return Ok((true, eff_locale, String::new()));
        }
        let role: Option<String> = conn
            .query_row(
                "SELECT role FROM project_memberships
                 WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'human'",
                params![project_id, executor_uid],
                |r| r.get(0),
            )
            .optional()?;
        if matches!(role.as_deref(), Some("project_admin" | "editor")) {
            Ok((true, eff_locale, String::new()))
        } else {
            Ok((
                false,
                eff_locale,
                "executor_lacks_project_write_role".to_owned(),
            ))
        }
    } else {
        let ag_row: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT status, locale, needs_owner_reconfirmation FROM agents WHERE agent_uid = ?1",
                params![executor_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((status, locale, needs_reconfirm)) = ag_row else {
            return Ok((false, "zh-CN".to_owned(), "agent_not_found".to_owned()));
        };
        let eff_locale = if locale.trim().is_empty() {
            "zh-CN".to_owned()
        } else {
            locale
        };
        if needs_reconfirm != 0 {
            return Ok((
                false,
                eff_locale,
                "agent_needs_owner_reconfirmation".to_owned(),
            ));
        }
        if status != "active" {
            return Ok((false, eff_locale, "agent_paused_or_revoked".to_owned()));
        }
        let pm_row: Option<(String, String)> = conn
            .query_row(
                "SELECT granted_actions, explicit_deny_actions
                 FROM project_memberships
                 WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
                params![project_id, executor_uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((g_raw, d_raw)) = pm_row else {
            return Ok((false, eff_locale, "agent_removed_from_project".to_owned()));
        };
        let grants = parse_string_list(&g_raw);
        let denies = parse_string_list(&d_raw);
        if let Some(req_cat) = action_required_category(action_type) {
            let denied = denies.iter().any(|d| d == "*" || d == req_cat);
            let granted = grants.iter().any(|g| {
                g == "*"
                    || g == req_cat
                    || (req_cat == "tables" && (g == "table_records" || g == "table_schema"))
            });
            if denied || !granted {
                return Ok((
                    false,
                    eff_locale,
                    format!("agent_missing_category:{req_cat}"),
                ));
            }
        }
        Ok((true, eff_locale, String::new()))
    }
}

fn has_valid_preauth(
    conn: &Connection,
    project_id: i64,
    executor_uid: &str,
    preauth_uid_opt: Option<&str>,
    action_config: &Value,
    now_ms: i64,
) -> Result<bool, rusqlite::Error> {
    // Destructive actions NEVER auto-commit via preauth!
    if action_config
        .get("delete")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(false);
    }
    let row: Option<(String, String)> = if let Some(puid) = preauth_uid_opt {
        conn.query_row(
            "SELECT preauth_uid, granted_by_uid
             FROM ai_pre_authorizations
             WHERE preauth_uid = ?1
               AND project_id = ?2
               AND subject_uid = ?3
               AND status = 'active'
               AND expires_at_ms > ?4",
            params![puid, project_id, executor_uid, now_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    } else {
        conn.query_row(
            "SELECT preauth_uid, granted_by_uid
             FROM ai_pre_authorizations
             WHERE project_id = ?1
               AND subject_uid = ?2
               AND status = 'active'
               AND expires_at_ms > ?3
             ORDER BY created_at_ms DESC LIMIT 1",
            params![project_id, executor_uid, now_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    };
    let Some((_puid, granted_by)) = row else {
        return Ok(false);
    };
    // Verify granter is an active human root_admin or project_admin!
    if is_human_root_admin(conn, &granted_by)? {
        return Ok(true);
    }
    let granter_ok: bool = conn
        .query_row(
            "SELECT 1
             FROM project_memberships pm
             JOIN users u ON u.user_uid = pm.subject_uid
             WHERE pm.project_id = ?1
               AND pm.subject_uid = ?2
               AND pm.subject_kind = 'human'
               AND pm.role = 'project_admin'
               AND u.account_kind = 'human'
               AND u.status = 'active'",
            params![project_id, granted_by],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    Ok(granter_ok)
}

#[allow(clippy::too_many_arguments)]
fn insert_failure_notification(
    tx: &Connection,
    project_id: i64,
    project_uid: &str,
    recipient_uid: &str,
    rule_uid: &str,
    rule_name: &str,
    run_uid: &str,
    actor_uid: &str,
    reason: &str,
    locale: &str,
    now_ms: i64,
) -> Result<(), AutomationError> {
    let notif_uid = format!("ntf_{}", rand_hex(10)?);
    let title = if locale.starts_with("en") {
        format!("Automation rule failed: {rule_name}")
    } else {
        format!("自动化规则执行失败：{rule_name}")
    };
    tx.execute(
        "INSERT INTO notifications (
            notif_uid, recipient_uid, project_id, project_uid, kind,
            resource_type, resource_uid, actor_uid, group_key,
            aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, 'automation_failed', 'automation', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
        params![
            notif_uid,
            recipient_uid,
            project_id,
            project_uid,
            rule_uid,
            actor_uid,
            format!("automation_failed:{rule_uid}:{run_uid}"),
            title,
            sanitize_agent_process_summary(reason),
            now_ms
        ],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_pending_approval_plan(
    tx: &Connection,
    project_id: i64,
    project_uid: &str,
    rule_uid: &str,
    rule_name: &str,
    action_type: &str,
    executor_uid: &str,
    executor_kind: &str,
    initiator_uid: &str,
    target_key: &str,
    now_ms: i64,
) -> Result<String, AutomationError> {
    let plan_uid = format!("acp_{}", rand_hex(10)?);
    let approval_uid = format!("apr_{}", rand_hex(10)?);
    let plan_hash = sha256_b64url(format!("{rule_uid}:{target_key}:{now_ms}").as_bytes());
    let expires_at = now_ms + 86_400_000;
    let title = format!("Automation approval: {rule_name} ({action_type})");
    let summary_json = json!({
        "rule_uid": rule_uid,
        "action_type": action_type,
        "target_key": target_key,
    })
    .to_string();
    let impact_json = json!({ "active_items_count": 1, "total_amount": 0.0 }).to_string();

    tx.execute(
        "INSERT INTO ai_change_plans (
            plan_uid, project_id, project_uid, session_uid, initiator_uid, executor_uid,
            channel, title, summary_json, status, scope_json, input_versions_json,
            target_versions_json, impact_summary_json, conflict_details_json,
            plan_hash, expires_at_ms, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, 'builtin_ai', ?6, ?7, 'pending_approval', '{}', '[]', '[]', ?8, '{}', ?9, ?10, ?11, ?11)",
        params![
            plan_uid,
            project_id,
            project_uid,
            initiator_uid,
            executor_uid,
            title,
            summary_json,
            impact_json,
            plan_hash,
            expires_at,
            now_ms
        ],
    )?;
    tx.execute(
        "INSERT INTO ai_approvals (
            approval_uid, plan_uid, project_id, project_uid, approval_kind, channel,
            initiator_uid, initiator_kind, executor_uid, executor_kind, bound_plan_hash,
            bound_input_versions_json, bound_target_versions_json, bound_active_item_uids_json,
            required_permission_json, status, decision_mode, preauth_uid, decided_by_uid,
            decided_by_kind, decision_reason, lock_verified_at_ms, verified_resource_keys_json,
            consumed_by_run_uid, consumed_at_ms, expires_at_ms, created_at_ms, updated_at_ms,
            decided_at_ms
         ) VALUES (?1, ?2, ?3, ?4, 'write_approval', 'builtin_ai', ?5, 'human', ?6, ?7, ?8, '[]', '[]', '[]', '{}', 'pending', 'manual', NULL, NULL, NULL, '', NULL, '[]', NULL, NULL, ?9, ?10, ?10, NULL)",
        params![
            approval_uid,
            plan_uid,
            project_id,
            project_uid,
            initiator_uid,
            executor_uid,
            executor_kind,
            plan_hash,
            expires_at,
            now_ms
        ],
    )?;
    Ok(approval_uid)
}

fn map_rule_row(row: &rusqlite::Row<'_>) -> Result<AutomationRuleRecord, rusqlite::Error> {
    let sched_raw: String = row.get(8)?;
    let filter_raw: String = row.get(10)?;
    let action_cfg_raw: String = row.get(12)?;
    let schedule_spec: ScheduleSpec = serde_json::from_str(&sched_raw).unwrap_or_default();
    let filter: Value = serde_json::from_str(&filter_raw).unwrap_or_else(|_| json!({}));
    let action_config: Value = serde_json::from_str(&action_cfg_raw).unwrap_or_else(|_| json!({}));
    Ok(AutomationRuleRecord {
        rule_uid: row.get(0)?,
        project_uid: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        template_key: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        paused_by_archive: row.get::<_, i64>(6)? != 0,
        trigger_type: row.get(7)?,
        schedule_spec,
        timezone: row.get(9)?,
        filter,
        action_type: row.get(11)?,
        action_config,
        executor_kind: row.get(13)?,
        executor_uid: row.get(14)?,
        approval_threshold: row.get(15)?,
        preauth_uid: row.get(16)?,
        max_runs_per_day: row.get(17)?,
        max_trigger_depth: row.get(18)?,
        notify_on_failure_uid: row.get(19)?,
        next_run_at_ms: row.get(20)?,
        last_run_at_ms: row.get(21)?,
        created_by_uid: row.get(22)?,
        created_at_ms: row.get(23)?,
        updated_at_ms: row.get(24)?,
    })
}

fn map_run_row(row: &rusqlite::Row<'_>) -> Result<AutomationRunRecord, rusqlite::Error> {
    Ok(AutomationRunRecord {
        run_uid: row.get(0)?,
        rule_uid: row.get(1)?,
        project_uid: row.get(2)?,
        trigger_mode: row.get(3)?,
        trigger_source: row.get(4)?,
        trigger_depth: row.get(5)?,
        cycle_key: row.get(6)?,
        target_key: row.get(7)?,
        dedupe_key: row.get(8)?,
        is_dry_run: row.get::<_, i64>(9)? != 0,
        status: row.get(10)?,
        effect_summary: row.get(11)?,
        created_resource_uid: row.get(12)?,
        error_message: row.get(13)?,
        started_at_ms: row.get(14)?,
        finished_at_ms: row.get(15)?,
    })
}

fn load_rule_with_project_id(
    conn: &Connection,
    rule_uid: &str,
) -> Result<Option<(i64, AutomationRuleRecord)>, rusqlite::Error> {
    conn.query_row(
        "SELECT rule_uid, project_uid, name, description, template_key, enabled,
                paused_by_archive, trigger_type, schedule_spec_json, timezone, filter_json,
                action_type, action_config_json, executor_kind, executor_uid,
                approval_threshold, preauth_uid, max_runs_per_day, max_trigger_depth,
                notify_on_failure_uid, next_run_at_ms, last_run_at_ms, created_by_uid,
                created_at_ms, updated_at_ms, project_id
         FROM automation_rules WHERE rule_uid = ?1",
        params![rule_uid],
        |r| Ok((r.get::<_, i64>(25)?, map_rule_row(r)?)),
    )
    .optional()
}

// ============================================================================
// AutomationService
// ============================================================================

#[derive(Clone)]
pub struct AutomationService {
    pool: Arc<DbPool>,
    webhooks: Option<WebhookService>,
}

impl AutomationService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self {
            pool,
            webhooks: None,
        }
    }

    pub fn with_webhooks(mut self, webhooks: WebhookService) -> Self {
        self.webhooks = Some(webhooks);
        self
    }

    /// Create a new automation rule. ALWAYS persisted with `enabled = 0` (R11/11.4#2b).
    pub async fn create_rule(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: CreateAutomationRuleInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AutomationRuleRecord, AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let name = input.name.trim().to_owned();
        if name.is_empty() {
            return Err(AutomationError::InvalidInput("name is required".to_owned()));
        }
        let trigger_type = input.trigger_type.trim().to_ascii_lowercase();
        if !matches!(
            trigger_type.as_str(),
            "schedule"
                | "task_changed"
                | "record_created"
                | "record_updated"
                | "file_uploaded"
                | "due_soon"
                | "overdue"
                | "webhook_inbound"
        ) {
            return Err(AutomationError::InvalidInput(format!(
                "unsupported trigger_type: {trigger_type}"
            )));
        }
        let action_type = input.action_type.trim().to_ascii_lowercase();
        if !matches!(
            action_type.as_str(),
            "create_task"
                | "notify"
                | "generate_report"
                | "run_autofill"
                | "dispatch_webhook"
                | "update_record"
        ) {
            return Err(AutomationError::InvalidInput(format!(
                "unsupported action_type: {action_type}"
            )));
        }
        let executor_kind = input.executor_kind.trim().to_ascii_lowercase();
        if executor_kind != "human" && executor_kind != "agent" {
            return Err(AutomationError::InvalidInput(
                "executor_kind must be 'human' or 'agent'".to_owned(),
            ));
        }
        let executor_uid = input
            .executor_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| actor.clone());
        let approval_threshold = input.approval_threshold.trim().to_ascii_lowercase();
        if !matches!(
            approval_threshold.as_str(),
            "always_preview" | "preauth_low_risk" | "manual_required"
        ) {
            return Err(AutomationError::InvalidInput(format!(
                "unsupported approval_threshold: {approval_threshold}"
            )));
        }
        let timezone = if input.timezone.trim().is_empty() {
            "UTC".to_owned()
        } else {
            input.timezone.trim().to_owned()
        };
        let max_runs_per_day = input
            .max_runs_per_day
            .unwrap_or(DEFAULT_MAX_RUNS_PER_DAY)
            .clamp(1, 10_000);
        let max_trigger_depth = input
            .max_trigger_depth
            .unwrap_or(DEFAULT_MAX_TRIGGER_DEPTH)
            .clamp(1, 10);
        let schedule_json = serde_json::to_string(&input.schedule_spec)
            .map_err(|e| AutomationError::Db(e.to_string()))?;
        let filter_val = if input.filter.is_null() {
            json!({})
        } else {
            input.filter
        };
        let action_cfg_val = if input.action_config.is_null() {
            json!({})
        } else {
            input.action_config
        };
        let filter_json = filter_val.to_string();
        let action_cfg_json = action_cfg_val.to_string();
        let dep_table_uid = input
            .table_uid
            .as_deref()
            .or_else(|| action_cfg_val.get("table_uid").and_then(Value::as_str))
            .or_else(|| filter_val.get("table_uid").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut dep_fields: BTreeSet<String> = BTreeSet::new();
        for f in &input.referenced_field_uids {
            let s = f.trim();
            if !s.is_empty() {
                dep_fields.insert(s.to_owned());
            }
        }
        for arr in [
            action_cfg_val
                .get("input_field_uids")
                .and_then(Value::as_array),
            filter_val
                .get("watched_field_uids")
                .and_then(Value::as_array),
            action_cfg_val
                .get("referenced_field_uids")
                .and_then(Value::as_array),
        ]
        .into_iter()
        .flatten()
        {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    dep_fields.insert(s.to_owned());
                }
            }
        }
        for s in [
            action_cfg_val
                .get("target_field_uid")
                .and_then(Value::as_str),
            action_cfg_val.get("field_uid").and_then(Value::as_str),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        {
            dep_fields.insert(s.to_owned());
        }
        let dep_field_list: Vec<String> = dep_fields.into_iter().collect();
        let rule_uid = format!("aut_{}", rand_hex(10)?);
        let desc = input.description.trim().to_owned();
        let template_key = input
            .template_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let preauth_uid = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let notify_uid = input
            .notify_on_failure_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AutomationRuleRecord, AutomationError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, proj_status) =
                        require_project_admin_or_root(&tx, &puid, &actor)?;
                    if proj_status != "active" {
                        return Err(AutomationError::Conflict(
                            "project is archived and read-only".to_owned(),
                        ));
                    }

                    // Always created DISABLED (enabled = 0, next_run_at_ms = NULL)!
                    tx.execute(
                        "INSERT INTO automation_rules (
                            rule_uid, project_id, project_uid, name, description, template_key,
                            enabled, paused_by_archive, trigger_type, schedule_spec_json,
                            timezone, filter_json, action_type, action_config_json,
                            executor_kind, executor_uid, approval_threshold, preauth_uid,
                            max_runs_per_day, max_trigger_depth, notify_on_failure_uid,
                            next_run_at_ms, last_run_at_ms, created_by_uid, created_at_ms,
                            updated_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, ?5, ?6,
                            0, 0, ?7, ?8,
                            ?9, ?10, ?11, ?12,
                            ?13, ?14, ?15, ?16,
                            ?17, ?18, ?19,
                            NULL, NULL, ?20, ?21, ?21
                         )",
                        params![
                            rule_uid,
                            project_id,
                            clean_puid,
                            name,
                            desc,
                            template_key,
                            trigger_type,
                            schedule_json,
                            timezone,
                            filter_json,
                            action_type,
                            action_cfg_json,
                            executor_kind,
                            executor_uid,
                            approval_threshold,
                            preauth_uid,
                            max_runs_per_day,
                            max_trigger_depth,
                            notify_uid,
                            actor,
                            now_ms
                        ],
                    )?;
                    if let Some(ref tuid) = dep_table_uid
                        && !dep_field_list.is_empty()
                    {
                        let tid_opt: Option<i64> = tx
                            .query_row(
                                "SELECT id FROM tbl_tables
                                 WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                params![project_id, tuid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(table_id) = tid_opt {
                            let detail = json!({
                                "kind": "automation_rule",
                                "dep_type": "automation_rule",
                                "rule_uid": rule_uid,
                                "table_uid": tuid,
                                "action_type": action_type,
                            });
                            for fuid in &dep_field_list {
                                let _ = register_field_dependency(
                                    &tx,
                                    table_id,
                                    fuid,
                                    "automation",
                                    &rule_uid,
                                    &name,
                                    &detail,
                                    now_ms,
                                );
                            }
                        }
                    }

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'automation.rule_created', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "rule={rule_uid},project={clean_puid},trigger={trigger_type},action={action_type},enabled=false"
                            ),
                            now_ms.to_string()
                        ],
                    )?;
                    let (_, rec) = load_rule_with_project_id(&tx, &rule_uid)?
                        .ok_or_else(|| AutomationError::NotFound("rule missing".to_owned()))?;
                    tx.commit()?;
                    Ok(rec)
                })())
            })
            .await?
    }

    pub async fn list_rules(
        &self,
        actor_uid: &str,
        project_uid_filter: Option<&str>,
    ) -> Result<Vec<AutomationRuleRecord>, AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let pfilter = project_uid_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<AutomationRuleRecord>, AutomationError> {
                    if let Some(ref puid) = pfilter {
                        let (project_id, _, _) =
                            require_project_admin_or_root(conn, puid, &actor)?;
                        let mut stmt = conn.prepare(
                            "SELECT rule_uid, project_uid, name, description, template_key, enabled,
                                    paused_by_archive, trigger_type, schedule_spec_json, timezone, filter_json,
                                    action_type, action_config_json, executor_kind, executor_uid,
                                    approval_threshold, preauth_uid, max_runs_per_day, max_trigger_depth,
                                    notify_on_failure_uid, next_run_at_ms, last_run_at_ms, created_by_uid,
                                    created_at_ms, updated_at_ms
                             FROM automation_rules
                             WHERE project_id = ?1
                             ORDER BY created_at_ms DESC",
                        )?;
                        let rows = stmt
                            .query_map(params![project_id], map_rule_row)?
                            .collect::<Result<Vec<_>, _>>()?;
                        return Ok(rows);
                    }
                    if !is_human_root_admin(conn, &actor)? {
                        return Err(AutomationError::Forbidden(
                            "root_admin permission required to list all automation rules".to_owned(),
                        ));
                    }
                    let mut stmt = conn.prepare(
                        "SELECT r.rule_uid, r.project_uid, r.name, r.description, r.template_key, r.enabled,
                                r.paused_by_archive, r.trigger_type, r.schedule_spec_json, r.timezone, r.filter_json,
                                r.action_type, r.action_config_json, r.executor_kind, r.executor_uid,
                                r.approval_threshold, r.preauth_uid, r.max_runs_per_day, r.max_trigger_depth,
                                r.notify_on_failure_uid, r.next_run_at_ms, r.last_run_at_ms, r.created_by_uid,
                                r.created_at_ms, r.updated_at_ms
                         FROM automation_rules r
                         JOIN projects p ON p.id = r.project_id
                         WHERE p.deleted_at_ms IS NULL
                         ORDER BY r.created_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], map_rule_row)?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })())
            })
            .await?
    }

    pub async fn set_rule_enabled(
        &self,
        actor_uid: &str,
        rule_uid: &str,
        enabled_override: Option<bool>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AutomationRuleRecord, AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let ruid = rule_uid.trim().to_owned();
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AutomationRuleRecord, AutomationError> {
                    let tx = conn.transaction()?;
                    let Some((_pid, cur)) = load_rule_with_project_id(&tx, &ruid)? else {
                        return Err(AutomationError::NotFound(format!(
                            "automation rule '{ruid}' not found"
                        )));
                    };
                    let (_, _, proj_status) =
                        require_project_admin_or_root(&tx, &cur.project_uid, &actor)?;
                    let next_enabled = enabled_override.unwrap_or(!cur.enabled);
                    if next_enabled && proj_status != "active" {
                        return Err(AutomationError::Conflict(
                            "cannot enable automation rule on an archived project".to_owned(),
                        ));
                    }
                    let next_run_at_ms = if next_enabled && cur.trigger_type == "schedule" {
                        compute_next_run_ms(&cur.schedule_spec, &cur.timezone, now_ms)
                    } else {
                        None
                    };
                    tx.execute(
                        "UPDATE automation_rules
                         SET enabled = ?1,
                             paused_by_archive = CASE WHEN ?1 = 1 THEN 0 ELSE paused_by_archive END,
                             next_run_at_ms = ?2,
                             updated_at_ms = ?3
                         WHERE rule_uid = ?4",
                        params![i64::from(next_enabled), next_run_at_ms, now_ms, ruid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'automation.rule_toggled', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("rule={ruid},enabled={next_enabled}"),
                            now_ms.to_string()
                        ],
                    )?;
                    let (_, updated) = load_rule_with_project_id(&tx, &ruid)?
                        .ok_or_else(|| AutomationError::NotFound("rule missing".to_owned()))?;
                    tx.commit()?;
                    Ok(updated)
                })())
            })
            .await?
    }

    pub async fn delete_rule(
        &self,
        actor_uid: &str,
        rule_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<(), AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let ruid = rule_uid.trim().to_owned();
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), AutomationError> {
                    let tx = conn.transaction()?;
                    let Some((_, cur)) = load_rule_with_project_id(&tx, &ruid)? else {
                        return Err(AutomationError::NotFound(format!(
                            "automation rule '{ruid}' not found"
                        )));
                    };
                    let _ = require_project_admin_or_root(&tx, &cur.project_uid, &actor)?;
                    let _ = unregister_consumer_dependencies(&tx, "automation", &ruid);
                    tx.execute(
                        "DELETE FROM automation_rules WHERE rule_uid = ?1",
                        params![ruid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'automation.rule_deleted', 'allowed', ?3, ?4)",
                        params![rid, actor, format!("rule={ruid}"), now_ms.to_string()],
                    )?;
                    tx.commit()?;
                    Ok(())
                })())
            })
            .await?
    }

    pub async fn list_runs(
        &self,
        actor_uid: &str,
        rule_uid: &str,
        limit: Option<usize>,
    ) -> Result<Vec<AutomationRunRecord>, AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let ruid = rule_uid.trim().to_owned();
        let lim = limit.unwrap_or(50).clamp(1, 200) as i64;
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<AutomationRunRecord>, AutomationError> {
                    let Some((_, cur)) = load_rule_with_project_id(conn, &ruid)? else {
                        return Err(AutomationError::NotFound(format!(
                            "automation rule '{ruid}' not found"
                        )));
                    };
                    let _ = require_project_admin_or_root(conn, &cur.project_uid, &actor)?;
                    let mut stmt = conn.prepare(
                        "SELECT run_uid, rule_uid, project_uid, trigger_mode, trigger_source,
                                trigger_depth, cycle_key, target_key, dedupe_key, is_dry_run,
                                status, effect_summary, created_resource_uid, error_message,
                                started_at_ms, finished_at_ms
                         FROM automation_runs
                         WHERE rule_uid = ?1
                         ORDER BY started_at_ms DESC, rowid DESC
                         LIMIT ?2",
                    )?;
                    let rows = stmt
                        .query_map(params![ruid, lim], map_run_row)?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })())
            })
            .await?
    }

    /// Dry-run simulation: ZERO writes to business tables, ZERO outbound webhooks,
    /// and ZERO dedupe key consumption. Records a `simulated` dry-run history entry.
    pub async fn simulate_rule(
        &self,
        actor_uid: &str,
        rule_uid: &str,
        target_key: Option<&str>,
        now_ms: i64,
    ) -> Result<AutomationRunRecord, AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let ruid = rule_uid.trim().to_owned();
        let tkey = target_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("dry-run-target")
            .to_owned();
        let run_uid = format!("arun_{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AutomationRunRecord, AutomationError> {
                    let tx = conn.transaction()?;
                    let Some((project_id, rule)) = load_rule_with_project_id(&tx, &ruid)? else {
                        return Err(AutomationError::NotFound(format!(
                            "automation rule '{ruid}' not found"
                        )));
                    };
                    let _ = require_project_admin_or_root(&tx, &rule.project_uid, &actor)?;
                    let (exec_ok, locale, deny_reason) = check_executor_live_auth(
                        &tx,
                        project_id,
                        &rule.executor_kind,
                        &rule.executor_uid,
                        &rule.action_type,
                    )?;
                    let preauth_ok = rule.approval_threshold == "preauth_low_risk"
                        && has_valid_preauth(
                            &tx,
                            project_id,
                            &rule.executor_uid,
                            rule.preauth_uid.as_deref(),
                            &rule.action_config,
                            now_ms,
                        )?;
                    let cycle_key = compute_cycle_key(&rule.schedule_spec, &rule.timezone, now_ms);
                    let dedupe_key = format!("{}:{cycle_key}:{tkey}", rule.rule_uid);

                    let summary = if locale.starts_with("en") {
                        format!(
                            "[Dry-Run] action={} target={} executor={}:{} auth_ok={} preauth_ok={} (zero writes)",
                            rule.action_type, tkey, rule.executor_kind, rule.executor_uid, exec_ok, preauth_ok
                        )
                    } else {
                        format!(
                            "[模拟预演] 动作={} 目标={} 执行主体={}:{} 权限有效={} 预授权有效={}（零业务写入）",
                            rule.action_type, tkey, rule.executor_kind, rule.executor_uid, exec_ok, preauth_ok
                        )
                    };
                    let err_msg = if exec_ok { String::new() } else { deny_reason };

                    tx.execute(
                        "INSERT INTO automation_runs (
                            run_uid, rule_uid, project_uid, trigger_mode, trigger_source,
                            trigger_depth, cycle_key, target_key, dedupe_key, is_dry_run,
                            status, effect_summary, created_resource_uid, error_message,
                            started_at_ms, finished_at_ms
                         ) VALUES (?1, ?2, ?3, 'dry_run', 'simulation', 0, ?4, ?5, ?6, 1, 'simulated', ?7, NULL, ?8, ?9, ?9)",
                        params![
                            run_uid,
                            rule.rule_uid,
                            rule.project_uid,
                            cycle_key,
                            tkey,
                            dedupe_key,
                            summary,
                            err_msg,
                            now_ms
                        ],
                    )?;
                    let rec = tx.query_row(
                        "SELECT run_uid, rule_uid, project_uid, trigger_mode, trigger_source,
                                trigger_depth, cycle_key, target_key, dedupe_key, is_dry_run,
                                status, effect_summary, created_resource_uid, error_message,
                                started_at_ms, finished_at_ms
                         FROM automation_runs WHERE run_uid = ?1",
                        params![run_uid],
                        map_run_row,
                    )?;
                    tx.commit()?;
                    Ok(rec)
                })())
            })
            .await?
    }

    /// Execute an automation rule for a specific `(cycle_key, target_key)` enforcing:
    /// disabled/archive check, 3-layer loop cutoff, live executor revocation check,
    /// daily quota, unified approval threshold, failure notifications, and executor locale.
    pub async fn execute_rule_for_target(
        &self,
        rule_uid: &str,
        input: ExecuteTargetInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AutomationRunRecord, AutomationError> {
        let ruid = rule_uid.trim().to_owned();
        let trigger_mode = match input.trigger_mode.as_deref() {
            Some("schedule" | "event" | "manual_backfill") => {
                input.trigger_mode.unwrap_or_else(|| "event".to_owned())
            }
            _ => "event".to_owned(),
        };
        let trigger_source = input.trigger_source.trim().to_owned();
        let trigger_depth = input.trigger_depth.max(0);
        let target_key = input
            .target_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_owned();
        let cycle_override = input
            .cycle_key_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let event_payload = input.event_payload.unwrap_or_else(|| json!({}));
        let rid = request_id.to_owned();
        let run_uid = format!("arun_{}", rand_hex(10)?);

        struct PostWebhookOp {
            event_type: String,
            project_uid: String,
            resource_type: String,
            resource_uid: String,
            summary: String,
        }

        let (run_rec, post_webhook): (AutomationRunRecord, Option<PostWebhookOp>) = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<(AutomationRunRecord, Option<PostWebhookOp>), AutomationError> {
                    let tx = conn.transaction()?;
                    let Some((project_id, rule)) = load_rule_with_project_id(&tx, &ruid)? else {
                        return Err(AutomationError::NotFound(format!(
                            "automation rule '{ruid}' not found"
                        )));
                    };
                    let proj_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM projects WHERE id = ?1 AND deleted_at_ms IS NULL",
                            params![project_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let cycle_key = cycle_override
                        .unwrap_or_else(|| compute_cycle_key(&rule.schedule_spec, &rule.timezone, now_ms));
                    let dedupe_key = format!("{}:{cycle_key}:{target_key}", rule.rule_uid);

                    let record_run = |tx: &Connection,
                                      status: &str,
                                      effect: &str,
                                      created_uid: Option<&str>,
                                      err_msg: &str|
                     -> Result<AutomationRunRecord, AutomationError> {
                        tx.execute(
                            "INSERT INTO automation_runs (
                                run_uid, rule_uid, project_uid, trigger_mode, trigger_source,
                                trigger_depth, cycle_key, target_key, dedupe_key, is_dry_run,
                                status, effect_summary, created_resource_uid, error_message,
                                started_at_ms, finished_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12, ?13, ?14, ?14)",
                            params![
                                run_uid,
                                rule.rule_uid,
                                rule.project_uid,
                                trigger_mode,
                                trigger_source,
                                trigger_depth,
                                cycle_key,
                                target_key,
                                dedupe_key,
                                status,
                                effect,
                                created_uid,
                                err_msg,
                                now_ms
                            ],
                        )?;
                        let rec = tx.query_row(
                            "SELECT run_uid, rule_uid, project_uid, trigger_mode, trigger_source,
                                    trigger_depth, cycle_key, target_key, dedupe_key, is_dry_run,
                                    status, effect_summary, created_resource_uid, error_message,
                                    started_at_ms, finished_at_ms
                             FROM automation_runs WHERE run_uid = ?1",
                            params![run_uid],
                            map_run_row,
                        )?;
                        Ok(rec)
                    };

                    // 1. Disabled or archived project -> skipped_disabled!
                    if !rule.enabled || proj_status.as_deref() != Some("active") {
                        let rec = record_run(
                            &tx,
                            "skipped_disabled",
                            "rule disabled or project archived",
                            None,
                            "",
                        )?;
                        tx.commit()?;
                        return Ok((rec, None));
                    }

                    // 2. Loop prevention (3 layers): source, depth, unique dedupe key
                    let self_tag = format!("automation:{}", rule.rule_uid);
                    if trigger_source.contains(&self_tag) || trigger_depth >= rule.max_trigger_depth {
                        let rec = record_run(
                            &tx,
                            "skipped_loop",
                            "blocked by automation loop guard",
                            None,
                            if trigger_source.contains(&self_tag) {
                                "self_origin_loop"
                            } else {
                                "max_trigger_depth_exceeded"
                            },
                        )?;
                        tx.commit()?;
                        return Ok((rec, None));
                    }

                    let already_ran: bool = tx
                        .query_row(
                            "SELECT 1 FROM automation_dedupe_keys
                             WHERE rule_uid = ?1 AND cycle_key = ?2 AND target_key = ?3",
                            params![rule.rule_uid, cycle_key, target_key],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if already_ran {
                        let rec = record_run(
                            &tx,
                            "skipped_duplicate",
                            "already executed for (rule, cycle, target)",
                            None,
                            "",
                        )?;
                        tx.commit()?;
                        return Ok((rec, None));
                    }

                    // 3. Live executor revocation & role check
                    let (exec_ok, locale, deny_reason) = check_executor_live_auth(
                        &tx,
                        project_id,
                        &rule.executor_kind,
                        &rule.executor_uid,
                        &rule.action_type,
                    )?;
                    let fail_recipient = rule
                        .notify_on_failure_uid
                        .as_deref()
                        .unwrap_or(&rule.created_by_uid);
                    if !exec_ok {
                        insert_failure_notification(
                            &tx,
                            project_id,
                            &rule.project_uid,
                            fail_recipient,
                            &rule.rule_uid,
                            &rule.name,
                            &run_uid,
                            &rule.executor_uid,
                            &deny_reason,
                            &locale,
                            now_ms,
                        )?;
                        record_denied_audit(
                            &tx,
                            &rid,
                            &rule.executor_uid,
                            "automation.run_denied_revoked",
                            &format!("rule={},reason={deny_reason}", rule.rule_uid),
                        )?;
                        let rec = record_run(
                            &tx,
                            "denied_revoked",
                            "executor revoked or missing live project permission",
                            None,
                            &deny_reason,
                        )?;
                        tx.commit()?;
                        return Ok((
                            rec,
                            Some(PostWebhookOp {
                                event_type: "automation.failed".to_owned(),
                                project_uid: rule.project_uid.clone(),
                                resource_type: "automation".to_owned(),
                                resource_uid: rule.rule_uid.clone(),
                                summary: "automation.failed".to_owned(),
                            }),
                        ));
                    }

                    // 4. Daily quota check (UTC day bucket of real non-dry-run executions)
                    let day_start_ms = now_ms - now_ms.rem_euclid(86_400_000);
                    let today_count: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM automation_runs
                         WHERE rule_uid = ?1
                           AND is_dry_run = 0
                           AND status IN ('succeeded', 'pending_approval')
                           AND started_at_ms >= ?2",
                        params![rule.rule_uid, day_start_ms],
                        |r| r.get(0),
                    )?;
                    if today_count >= rule.max_runs_per_day {
                        let q_err = format!(
                            "daily quota exceeded ({today_count}/{})",
                            rule.max_runs_per_day
                        );
                        insert_failure_notification(
                            &tx,
                            project_id,
                            &rule.project_uid,
                            fail_recipient,
                            &rule.rule_uid,
                            &rule.name,
                            &run_uid,
                            &rule.executor_uid,
                            &q_err,
                            &locale,
                            now_ms,
                        )?;
                        let rec = record_run(
                            &tx,
                            "quota_exceeded",
                            "daily run quota reached",
                            None,
                            &q_err,
                        )?;
                        tx.commit()?;
                        return Ok((
                            rec,
                            Some(PostWebhookOp {
                                event_type: "automation.failed".to_owned(),
                                project_uid: rule.project_uid.clone(),
                                resource_type: "automation".to_owned(),
                                resource_uid: rule.rule_uid.clone(),
                                summary: "automation.failed".to_owned(),
                            }),
                        ));
                    }

                    // 5. Unified approval threshold (PRD 10.3)
                    let can_auto_commit = rule.approval_threshold == "preauth_low_risk"
                        && has_valid_preauth(
                            &tx,
                            project_id,
                            &rule.executor_uid,
                            rule.preauth_uid.as_deref(),
                            &rule.action_config,
                            now_ms,
                        )?;

                    if !can_auto_commit {
                        let apr_uid = insert_pending_approval_plan(
                            &tx,
                            project_id,
                            &rule.project_uid,
                            &rule.rule_uid,
                            &rule.name,
                            &rule.action_type,
                            &rule.executor_uid,
                            &rule.executor_kind,
                            &rule.created_by_uid,
                            &target_key,
                            now_ms,
                        )?;
                        tx.execute(
                            "INSERT INTO automation_dedupe_keys (rule_uid, cycle_key, target_key, run_uid, created_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![rule.rule_uid, cycle_key, target_key, run_uid, now_ms],
                        )?;
                        let next_run = if rule.trigger_type == "schedule" {
                            compute_next_run_ms(&rule.schedule_spec, &rule.timezone, now_ms)
                        } else {
                            None
                        };
                        tx.execute(
                            "UPDATE automation_rules SET last_run_at_ms = ?1, next_run_at_ms = ?2, updated_at_ms = ?1 WHERE rule_uid = ?3",
                            params![now_ms, next_run, rule.rule_uid],
                        )?;
                        let summary = if locale.starts_with("en") {
                            format!(
                                "Pending human approval ({apr_uid}) for {} on target={target_key}",
                                rule.action_type
                            )
                        } else {
                            format!(
                                "已生成待审批变更单（{apr_uid}），动作={}，目标={target_key}",
                                rule.action_type
                            )
                        };
                        let rec = record_run(
                            &tx,
                            "pending_approval",
                            &summary,
                            Some(&apr_uid),
                            "",
                        )?;
                        tx.commit()?;
                        return Ok((rec, None));
                    }

                    // 6. Execute pre-authorized low-risk action atomically!
                    let mut created_res_uid: Option<String> = None;
                    let mut webhook_op: Option<PostWebhookOp> = None;
                    let action_effect: String = match rule.action_type.as_str() {
                        "create_task" => {
                            let tuid = format!("tsk_{}", rand_hex(10)?);
                            let base_title = rule
                                .action_config
                                .get("title")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&rule.name);
                            let full_title = if target_key == "default" {
                                base_title.to_owned()
                            } else {
                                format!("{base_title} [{target_key}]")
                            };
                            let desc = format!(
                                "{} [source:automation:{}]",
                                rule.action_config
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&rule.description),
                                rule.rule_uid
                            );
                            tx.execute(
                                "INSERT INTO tasks (
                                    task_uid, project_id, title, description, status,
                                    is_cancelled, priority, assignee_uid, assignee_kind,
                                    sort_order, created_by_uid, updated_by_uid,
                                    created_at_ms, updated_at_ms, version
                                 ) VALUES (?1, ?2, ?3, ?4, 'todo', 0, 'medium', ?5, ?6, 0, ?5, ?5, ?7, ?7, 1)",
                                params![
                                    tuid,
                                    project_id,
                                    full_title,
                                    desc,
                                    rule.executor_uid,
                                    rule.executor_kind,
                                    now_ms
                                ],
                            )?;
                            created_res_uid = Some(tuid.clone());
                            if locale.starts_with("en") {
                                format!("Created task {tuid} for target={target_key}")
                            } else {
                                format!("已自动创建任务 {tuid}（目标={target_key}）")
                            }
                        }
                        "notify" => {
                            let nuid = format!("ntf_{}", rand_hex(10)?);
                            let recipient = rule
                                .action_config
                                .get("recipient_uid")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&rule.created_by_uid);
                            let msg = rule
                                .action_config
                                .get("message")
                                .and_then(Value::as_str)
                                .map(sanitize_agent_process_summary)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| format!("Automation notice: {}", rule.name));
                            tx.execute(
                                "INSERT INTO notifications (
                                    notif_uid, recipient_uid, project_id, project_uid, kind,
                                    resource_type, resource_uid, actor_uid, group_key,
                                    aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, 'automation_notify', 'automation', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                                params![
                                    nuid,
                                    recipient,
                                    project_id,
                                    rule.project_uid,
                                    rule.rule_uid,
                                    rule.executor_uid,
                                    format!("automation_notify:{}:{run_uid}", rule.rule_uid),
                                    rule.name,
                                    msg,
                                    now_ms
                                ],
                            )?;
                            created_res_uid = Some(nuid.clone());
                            if locale.starts_with("en") {
                                format!("Sent notification {nuid} to {recipient}")
                            } else {
                                format!("已发送通知 {nuid} 给 {recipient}")
                            }
                        }
                        "generate_report" => {
                            let duid = format!("doc_{}", rand_hex(10)?);
                            let block_uid = format!("blk_{}", rand_hex(8)?);
                            let (title, plain) = if locale.starts_with("en") {
                                (
                                    format!("Report: {} ({cycle_key})", rule.name),
                                    format!(
                                        "Automated project report generated by {} for cycle {cycle_key} [source:automation:{}]",
                                        rule.name, rule.rule_uid
                                    ),
                                )
                            } else {
                                (
                                    format!("自动报告：{}（{cycle_key}）", rule.name),
                                    format!(
                                        "由自动化规则 {} 生成的项目进展报告（周期 {cycle_key}）[source:automation:{}]",
                                        rule.name, rule.rule_uid
                                    ),
                                )
                            };
                            let order_json = json!([block_uid]).to_string();
                            let block_content = json!([{ "type": "text", "text": plain }]).to_string();
                            tx.execute(
                                "INSERT INTO doc_documents (
                                    doc_uid, project_id, title, current_version, plain_text,
                                    block_order_json, created_by_uid, updated_by_uid,
                                    created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?6, ?7, ?7)",
                                params![
                                    duid,
                                    project_id,
                                    title,
                                    plain,
                                    order_json,
                                    rule.executor_uid,
                                    now_ms
                                ],
                            )?;
                            let doc_id = tx.last_insert_rowid();
                            let block_hash = crate::documents::canonical_block_hash(
                                "paragraph",
                                "{}",
                                &block_content,
                            );
                            tx.execute(
                                "INSERT INTO doc_blocks (
                                    doc_id, block_uid, block_type, attrs_json, content_json,
                                    plain_text, position, content_hash, created_version, updated_version
                                 ) VALUES (?1, ?2, 'paragraph', '{}', ?3, ?4, 0, ?5, 1, 1)",
                                params![doc_id, block_uid, block_content, plain, block_hash],
                            )?;
                            crate::documents::record_doc_version_tx(
                                &tx,
                                doc_id,
                                1,
                                0,
                                &rule.executor_uid,
                                "initial",
                                None,
                                true,
                                now_ms,
                            )?;
                            created_res_uid = Some(duid.clone());
                            if locale.starts_with("en") {
                                format!("Generated report document {duid}: {title}")
                            } else {
                                format!("已自动生成报告文档 {duid}：{title}")
                            }
                        }
                        "run_autofill" => {
                            let tuid_opt = rule
                                .action_config
                                .get("table_uid")
                                .and_then(Value::as_str)
                                .or_else(|| event_payload.get("table_uid").and_then(Value::as_str))
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            let target_fuid_opt = rule
                                .action_config
                                .get("target_field_uid")
                                .and_then(Value::as_str)
                                .or_else(|| rule.action_config.get("field_uid").and_then(Value::as_str))
                                .map(str::trim)
                                .filter(|s| !s.is_empty());

                            let mut filled_cnt = 0usize;
                            let mut protected_manual_cnt = 0usize;
                            if let (Some(tuid), Some(tfuid)) = (tuid_opt, target_fuid_opt) {
                                let tid_opt: Option<i64> = tx
                                    .query_row(
                                        "SELECT id FROM tbl_tables
                                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                        params![project_id, tuid],
                                        |r| r.get(0),
                                    )
                                    .optional()?;
                                if let Some(table_id) = tid_opt {
                                    let tbl_fields =
                                        crate::tables::load_fields_for_table(&tx, table_id)
                                            .map_err(|e| AutomationError::Db(e.to_string()))?;
                                    let mut tbl_field_ids: HashMap<String, i64> = HashMap::new();
                                    {
                                        let mut fstmt = tx.prepare(
                                            "SELECT field_uid, id FROM tbl_fields
                                             WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                                        )?;
                                        for frow in fstmt.query_map(params![table_id], |r| {
                                            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                                        })? {
                                            let (fuid, fid) = frow?;
                                            tbl_field_ids.insert(fuid, fid);
                                        }
                                    }
                                    let cfg_uid_opt: Option<String> = tx
                                        .query_row(
                                            "SELECT config_uid FROM tbl_ai_fill_configs
                                             WHERE table_id = ?1 AND field_uid = ?2 LIMIT 1",
                                            params![table_id, tfuid],
                                            |r| r.get(0),
                                        )
                                        .optional()?;
                                    let mut rec_rows: Vec<(i64, String, String, i64)> = Vec::new();
                                    let single_rec: Option<(i64, String, String, i64)> = tx
                                        .query_row(
                                            "SELECT id, record_uid, values_json, version
                                             FROM tbl_records
                                             WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                            params![table_id, target_key],
                                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                                        )
                                        .optional()?;
                                    if let Some(sr) = single_rec {
                                        rec_rows.push(sr);
                                    } else {
                                        let mut rstmt = tx.prepare(
                                            "SELECT id, record_uid, values_json, version
                                             FROM tbl_records
                                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                             ORDER BY id ASC LIMIT 50",
                                        )?;
                                        for r in rstmt.query_map(params![table_id], |row| {
                                            Ok((
                                                row.get::<_, i64>(0)?,
                                                row.get::<_, String>(1)?,
                                                row.get::<_, String>(2)?,
                                                row.get::<_, i64>(3)?,
                                            ))
                                        })? {
                                            rec_rows.push(r?);
                                        }
                                    }

                                    let fill_val_cfg = rule
                                        .action_config
                                        .get("fill_value")
                                        .cloned()
                                        .unwrap_or_else(|| json!("Categorized"));
                                    let input_fuids: Vec<String> = rule
                                        .action_config
                                        .get("input_field_uids")
                                        .and_then(Value::as_array)
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(Value::as_str)
                                                .map(str::to_owned)
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    let src_tag = format!("automation:{}", rule.rule_uid);

                                    for (rec_id, rec_uid, vals_raw, rec_ver) in rec_rows {
                                        let origin: Option<String> = tx
                                            .query_row(
                                                "SELECT origin FROM tbl_record_field_origins
                                                 WHERE record_id = ?1 AND field_uid = ?2 LIMIT 1",
                                                params![rec_id, tfuid],
                                                |r| r.get(0),
                                            )
                                            .optional()?;
                                        if origin.as_deref() == Some("manual") {
                                            protected_manual_cnt += 1;
                                            continue;
                                        }
                                        let mut map = serde_json::from_str::<
                                            serde_json::Map<String, Value>,
                                        >(&vals_raw)
                                        .unwrap_or_default();
                                        let computed_val = if let Some(first_in) = input_fuids.first()
                                            && let Some(iv) = map.get(first_in).and_then(Value::as_str)
                                            && !iv.trim().is_empty()
                                            && rule.action_config.get("fill_value").is_none()
                                        {
                                            json!(format!("auto:{}", iv.trim()))
                                        } else {
                                            fill_val_cfg.clone()
                                        };
                                        map.insert(tfuid.to_owned(), computed_val);
                                        let new_vals = serde_json::to_string(&map)
                                            .unwrap_or_else(|_| "{}".to_owned());
                                        tx.execute(
                                            "UPDATE tbl_records
                                             SET values_json = ?1, version = version + 1,
                                                 updated_by_uid = ?2, updated_at_ms = ?3
                                             WHERE id = ?4",
                                            params![new_vals, rule.executor_uid, now_ms, rec_id],
                                        )?;
                                        crate::table_fields::sync_record_typed_indexes_v2(
                                            &tx,
                                            table_id,
                                            rec_id,
                                            &tbl_fields,
                                            &tbl_field_ids,
                                            &map,
                                        )
                                        .map_err(|e| match e {
                                            crate::tables::TableError::Conflict(msg) => {
                                                AutomationError::Conflict(msg)
                                            }
                                            other => AutomationError::Db(other.to_string()),
                                        })?;
                                        tx.execute(
                                            "INSERT INTO tbl_record_field_origins (
                                                record_id, field_uid, origin, updated_by_uid, updated_at_ms
                                             ) VALUES (?1, ?2, 'ai_autofill', ?3, ?4)
                                             ON CONFLICT(record_id, field_uid) DO UPDATE SET
                                                origin = 'ai_autofill',
                                                updated_by_uid = excluded.updated_by_uid,
                                                updated_at_ms = excluded.updated_at_ms",
                                            params![rec_id, tfuid, rule.executor_uid, now_ms],
                                        )?;
                                        if let Some(ref cfg_uid) = cfg_uid_opt {
                                            let in_hash = sha256_b64url(vals_raw.as_bytes());
                                            let _ = tx.execute(
                                                "INSERT INTO tbl_ai_fill_cell_states (
                                                    record_id, record_uid, field_uid, config_uid,
                                                    last_input_hash, last_input_version, status,
                                                    model_uid, model_id, source_summary_json,
                                                    failure_reason, trigger_source, ran_at_ms
                                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'succeeded', NULL, NULL, '{}', '', ?7, ?8)
                                                 ON CONFLICT(record_id, field_uid) DO UPDATE SET
                                                    status = 'succeeded',
                                                    last_input_hash = excluded.last_input_hash,
                                                    last_input_version = excluded.last_input_version,
                                                    trigger_source = excluded.trigger_source,
                                                    ran_at_ms = excluded.ran_at_ms",
                                                params![
                                                    rec_id,
                                                    rec_uid,
                                                    tfuid,
                                                    cfg_uid,
                                                    in_hash,
                                                    rec_ver,
                                                    src_tag,
                                                    now_ms
                                                ],
                                            );
                                        }
                                        if created_res_uid.is_none() {
                                            created_res_uid = Some(rec_uid);
                                        }
                                        filled_cnt += 1;
                                    }
                                }
                            }
                            if locale.starts_with("en") {
                                format!(
                                    "Autofill completed: filled={filled_cnt}, protected_manual={protected_manual_cnt} (target={target_key})"
                                )
                            } else {
                                format!(
                                    "AI 填充完成：已填充 {filled_cnt} 条，保护手工编辑 {protected_manual_cnt} 条（目标={target_key}）"
                                )
                            }
                        }
                        "dispatch_webhook" => {
                            let ev_type = rule
                                .action_config
                                .get("event_type")
                                .and_then(Value::as_str)
                                .unwrap_or("automation.triggered")
                                .to_owned();
                            webhook_op = Some(PostWebhookOp {
                                event_type: ev_type.clone(),
                                project_uid: rule.project_uid.clone(),
                                resource_type: "automation".to_owned(),
                                resource_uid: rule.rule_uid.clone(),
                                summary: ev_type.clone(),
                            });
                            if locale.starts_with("en") {
                                format!("Queued outbound summary webhook ({ev_type})")
                            } else {
                                format!("已入队外发摘要 Webhook（{ev_type}）")
                            }
                        }
                        other => {
                            if locale.starts_with("en") {
                                format!("Executed pre-authorized {other} for target={target_key}")
                            } else {
                                format!("已执行预授权动作 {other}（目标={target_key}）")
                            }
                        }
                    };

                    tx.execute(
                        "INSERT INTO automation_dedupe_keys (rule_uid, cycle_key, target_key, run_uid, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![rule.rule_uid, cycle_key, target_key, run_uid, now_ms],
                    )?;
                    let next_run = if rule.trigger_type == "schedule" {
                        compute_next_run_ms(&rule.schedule_spec, &rule.timezone, now_ms)
                    } else {
                        None
                    };
                    tx.execute(
                        "UPDATE automation_rules SET last_run_at_ms = ?1, next_run_at_ms = ?2, updated_at_ms = ?1 WHERE rule_uid = ?3",
                        params![now_ms, next_run, rule.rule_uid],
                    )?;

                    let act_uid = format!("act-{}", rand_hex(10)?);
                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'automation', 'automation.run_succeeded', 'automation', ?6, 1, ?7, NULL, 1, 0, '[]', ?8)",
                        params![
                            act_uid,
                            project_id,
                            rule.project_uid,
                            rule.executor_uid,
                            rule.executor_kind,
                            rule.rule_uid,
                            sanitize_agent_process_summary(&action_effect),
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'automation.run_succeeded', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            rule.executor_uid,
                            format!(
                                "rule={},run={run_uid},cycle={cycle_key},target={target_key},action={}",
                                rule.rule_uid, rule.action_type
                            ),
                            now_ms.to_string()
                        ],
                    )?;

                    let rec = record_run(
                        &tx,
                        "succeeded",
                        &action_effect,
                        created_res_uid.as_deref(),
                        "",
                    )?;
                    tx.commit()?;
                    Ok((rec, webhook_op))
                })())
            })
            .await??;

        if let (Some(wh), Some(op)) = (&self.webhooks, post_webhook) {
            let _ = wh
                .enqueue_event(
                    &op.event_type,
                    Some(&op.project_uid),
                    &op.resource_type,
                    &op.resource_uid,
                    None,
                    &op.summary,
                    now_ms,
                )
                .await;
        }
        Ok(run_rec)
    }

    /// Manual backfill for one or more targets under admin authorization.
    pub async fn backfill_rule(
        &self,
        actor_uid: &str,
        rule_uid: &str,
        target_keys: Vec<String>,
        cycle_key_override: Option<&str>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<Vec<AutomationRunRecord>, AutomationError> {
        let actor = actor_uid.trim().to_owned();
        let ruid = rule_uid.trim().to_owned();
        // Verify admin permission on rule's project before running backfill.
        self.pool
            .read({
                let actor = actor.clone();
                let ruid = ruid.clone();
                move |conn| {
                    Ok((|| -> Result<(), AutomationError> {
                        let Some((_, cur)) = load_rule_with_project_id(conn, &ruid)? else {
                            return Err(AutomationError::NotFound(format!(
                                "automation rule '{ruid}' not found"
                            )));
                        };
                        let _ = require_project_admin_or_root(conn, &cur.project_uid, &actor)?;
                        Ok(())
                    })())
                }
            })
            .await??;

        let targets: Vec<String> = if target_keys.is_empty() {
            vec!["default".to_owned()]
        } else {
            target_keys
                .into_iter()
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect()
        };
        let mut runs = Vec::with_capacity(targets.len());
        for tkey in targets {
            let run = self
                .execute_rule_for_target(
                    &ruid,
                    ExecuteTargetInput {
                        trigger_mode: Some("manual_backfill".to_owned()),
                        trigger_source: format!("manual:{actor}"),
                        trigger_depth: 0,
                        target_key: Some(tkey),
                        cycle_key_override: cycle_key_override.map(str::to_owned),
                        event_payload: None,
                    },
                    request_id,
                    now_ms,
                )
                .await?;
            runs.push(run);
        }
        Ok(runs)
    }

    /// Instantiate a rule from one of the 6 built-in bilingual templates (ALWAYS created disabled!).
    pub async fn create_rule_from_template(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: CreateFromTemplateInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AutomationRuleRecord, AutomationError> {
        let key = input.template_key.trim().to_ascii_lowercase();
        let Some(tpl) = list_builtin_templates().into_iter().find(|t| t.key == key) else {
            return Err(AutomationError::NotFound(format!(
                "automation template '{key}' not found"
            )));
        };

        // Determine actor locale for default template name/description if caller omitted custom ones.
        let actor_locale: String = self
            .pool
            .read({
                let a = actor_uid.trim().to_owned();
                move |conn| {
                    conn.query_row(
                        "SELECT locale FROM users WHERE user_uid = ?1",
                        params![a],
                        |r| r.get(0),
                    )
                    .optional()
                    .map(|o| o.unwrap_or_else(|| "zh-CN".to_owned()))
                    .map_err(DbError::from)
                }
            })
            .await
            .unwrap_or_else(|_| "zh-CN".to_owned());

        let default_name = if actor_locale.starts_with("en") {
            tpl.name_en
        } else {
            tpl.name_zh
        };
        let default_desc = if actor_locale.starts_with("en") {
            tpl.description_en
        } else {
            tpl.description_zh
        };

        let merged_action_cfg = match input.action_config {
            Some(Value::Object(mut user_map)) => {
                let mut base = tpl
                    .default_action_config
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                base.append(&mut user_map);
                Value::Object(base)
            }
            Some(v) if !v.is_null() => v,
            _ => tpl.default_action_config,
        };
        let merged_filter = match input.filter {
            Some(v) if !v.is_null() => v,
            _ => tpl.default_filter,
        };

        self.create_rule(
            actor_uid,
            project_uid,
            CreateAutomationRuleInput {
                name: input
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or(default_name),
                description: input
                    .description
                    .as_deref()
                    .map(str::trim)
                    .map(str::to_owned)
                    .unwrap_or(default_desc),
                template_key: Some(tpl.key),
                trigger_type: input
                    .trigger_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or(tpl.trigger_type),
                schedule_spec: input.schedule_spec.unwrap_or(tpl.default_schedule_spec),
                timezone: input
                    .timezone
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| "UTC".to_owned()),
                filter: merged_filter,
                action_type: tpl.action_type,
                action_config: merged_action_cfg,
                executor_kind: input
                    .executor_kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| "human".to_owned()),
                executor_uid: input.executor_uid,
                approval_threshold: input
                    .approval_threshold
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or(tpl.default_approval_threshold),
                preauth_uid: input.preauth_uid,
                max_runs_per_day: input.max_runs_per_day,
                max_trigger_depth: input.max_trigger_depth,
                notify_on_failure_uid: input.notify_on_failure_uid,
                table_uid: input.table_uid,
                referenced_field_uids: input.referenced_field_uids,
            },
            request_id,
            now_ms,
        )
        .await
    }

    /// Dispatch a live project event across all matching enabled automation rules (all 7 trigger types).
    ///
    /// Archived projects always return empty (zero runs). Evaluates `filter_json` (event_type,
    /// status, table_uid, watched_field_uids vs changed_field_uids), runs matching enabled rules
    /// with full loop/dedupe/quota/approval guards, and marks consumed `inbound_webhook_events`.
    #[allow(clippy::too_many_arguments)]
    pub async fn dispatch_project_event(
        &self,
        project_uid: &str,
        trigger_type: &str,
        target_key: &str,
        cycle_key_opt: Option<&str>,
        event_payload: Value,
        trigger_source: &str,
        trigger_depth: i64,
        now_ms: i64,
    ) -> Result<Vec<AutomationRunRecord>, AutomationError> {
        let puid = project_uid.trim().to_owned();
        let ttype = trigger_type.trim().to_ascii_lowercase();
        let tkey = if target_key.trim().is_empty() {
            "default".to_owned()
        } else {
            target_key.trim().to_owned()
        };

        let matching_rules: Vec<AutomationRuleRecord> = self
            .pool
            .read({
                let puid = puid.clone();
                let ttype = ttype.clone();
                move |conn| {
                    let proj_active: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM projects
                             WHERE project_uid = ?1 AND deleted_at_ms IS NULL AND status = 'active'",
                            params![puid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(project_id) = proj_active else {
                        return Ok(Vec::new());
                    };
                    let mut stmt = conn.prepare(
                        "SELECT rule_uid, project_uid, name, description, template_key, enabled,
                                paused_by_archive, trigger_type, schedule_spec_json, timezone, filter_json,
                                action_type, action_config_json, executor_kind, executor_uid,
                                approval_threshold, preauth_uid, max_runs_per_day, max_trigger_depth,
                                notify_on_failure_uid, next_run_at_ms, last_run_at_ms, created_by_uid,
                                created_at_ms, updated_at_ms
                         FROM automation_rules
                         WHERE project_id = ?1 AND enabled = 1 AND trigger_type = ?2
                         ORDER BY created_at_ms ASC",
                    )?;
                    let rows = stmt
                        .query_map(params![project_id, ttype], map_rule_row)?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                }
            })
            .await?;

        let mut runs = Vec::new();
        let mut consumed_inbound = false;
        for rule in matching_rules {
            if !filter_matches_event(&rule.filter, &event_payload) {
                continue;
            }
            let effective_cycle = cycle_key_opt
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let run = self
                .execute_rule_for_target(
                    &rule.rule_uid,
                    ExecuteTargetInput {
                        trigger_mode: Some(
                            if ttype == "schedule" {
                                "schedule"
                            } else {
                                "event"
                            }
                            .to_owned(),
                        ),
                        trigger_source: trigger_source.to_owned(),
                        trigger_depth,
                        target_key: Some(tkey.clone()),
                        cycle_key_override: effective_cycle,
                        event_payload: Some(event_payload.clone()),
                    },
                    &format!("evt-{}", rand_hex(6)?),
                    now_ms,
                )
                .await?;
            if ttype == "webhook_inbound"
                && (run.status == "succeeded" || run.status == "pending_approval")
            {
                consumed_inbound = true;
            }
            runs.push(run);
        }

        if consumed_inbound
            && let Some(inevt_uid) = event_payload
                .get("inbound_event_uid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        {
            let _ = self
                .pool
                .write(move |conn| {
                    conn.execute(
                        "UPDATE inbound_webhook_events SET status = 'consumed' WHERE inbound_event_uid = ?1",
                        params![inevt_uid],
                    )?;
                    Ok(())
                })
                .await;
        }

        Ok(runs)
    }
}

fn filter_matches_event(filter: &Value, payload: &Value) -> bool {
    let Some(fobj) = filter.as_object() else {
        return true;
    };
    if let Some(req_ev) = fobj
        .get("event_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        && payload
            .get("event_type")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(|ev| !ev.eq_ignore_ascii_case(req_ev))
    {
        return false;
    }
    if let Some(req_st) = fobj
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        && payload
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(|st| !st.eq_ignore_ascii_case(req_st))
    {
        return false;
    }
    if let Some(req_tbl) = fobj
        .get("table_uid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(ev_tbl) = payload
            .get("table_uid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && ev_tbl != req_tbl
    {
        return false;
    }
    if let Some(watched) = fobj.get("watched_field_uids").and_then(Value::as_array) {
        let watched_set: Vec<&str> = watched
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !watched_set.is_empty()
            && let Some(changed) = payload.get("changed_field_uids").and_then(Value::as_array)
        {
            let hit = changed
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .any(|c| watched_set.contains(&c));
            if !hit {
                return false;
            }
        }
    }
    true
}
