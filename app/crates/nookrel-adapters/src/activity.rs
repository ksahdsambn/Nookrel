//! Project & global activity feed (reverse chronological, batch expansion with
//! success/failure shown once, actor/channel/project/action/date filters, version jump)
//! and separate root_admin-only Security Audit query service (T046+).

use crate::db::DbPool;
use crate::fill_random;
use crate::tasks::parse_iso_date;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;
use time::{OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

#[derive(Debug, Error)]
pub enum ActivityError {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<crate::db::DbError> for ActivityError {
    fn from(e: crate::db::DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for ActivityError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchActivityItem {
    pub resource_uid: String,
    pub outcome: String, // "ok" | "failed"
    pub detail: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityRecord {
    pub activity_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub actor_uid: String,
    pub actor_display_name: String,
    pub actor_kind: String,
    pub channel: String,
    pub action: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub resource_version: i64,
    pub summary: String,
    pub batch_uid: Option<String>,
    pub batch_success_count: i64,
    pub batch_failed_count: i64,
    pub batch_items: Vec<BatchActivityItem>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActivityQuery {
    pub project_uid: Option<String>,
    pub actor_uid: Option<String>,
    pub action: Option<String>,
    pub channel: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RecordActivityInput {
    pub project_uid: String,
    pub actor_uid: String,
    pub actor_kind: String,
    pub channel: String,
    pub action: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub resource_version: i64,
    pub summary: String,
    pub batch_uid: Option<String>,
    pub batch_success_count: i64,
    pub batch_failed_count: i64,
    pub batch_items: Vec<BatchActivityItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityAuditRecord {
    pub id: i64,
    pub request_id: String,
    pub actor_id: String,
    pub action: String,
    pub outcome: String,
    pub detail: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AuditQuery {
    pub action: Option<String>,
    pub outcome: Option<String>,
    pub actor_id: Option<String>,
}

#[derive(Clone)]
pub struct ActivityService {
    pool: Arc<DbPool>,
}

fn gen_uid(prefix: &str) -> Result<String, ActivityError> {
    let mut buf = [0u8; 10];
    fill_random(&mut buf).map_err(|e| ActivityError::Db(e.to_string()))?;
    let mut out = String::with_capacity(prefix.len() + 21);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn date_start_ms(iso: &str) -> Option<i64> {
    let d = parse_iso_date(iso).ok()?;
    let dt = PrimitiveDateTime::new(d, Time::MIDNIGHT).assume_offset(UtcOffset::UTC);
    Some((dt.unix_timestamp_nanos() / 1_000_000) as i64)
}

fn date_end_ms(iso: &str) -> Option<i64> {
    let d = parse_iso_date(iso).ok()?;
    let t = Time::from_hms_milli(23, 59, 59, 999).ok()?;
    let dt = PrimitiveDateTime::new(d, t).assume_offset(UtcOffset::UTC);
    Some((dt.unix_timestamp_nanos() / 1_000_000) as i64)
}

impl ActivityService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn record(&self, input: RecordActivityInput) -> Result<String, ActivityError> {
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<String, ActivityError> {
                    let project_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1",
                            params![input.project_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(pid) = project_id else {
                        return Err(ActivityError::NotFound);
                    };
                    let activity_uid = gen_uid("act")?;
                    let items_json = serde_json::to_string(&input.batch_items)
                        .map_err(|e| ActivityError::Db(e.to_string()))?;
                    let ts = now_ms();
                    conn.execute(
                        "INSERT OR IGNORE INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind, channel,
                            action, resource_type, resource_uid, resource_version, summary,
                            batch_uid, batch_success_count, batch_failed_count, batch_items_json,
                            created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                        params![
                            activity_uid,
                            pid,
                            input.project_uid,
                            input.actor_uid,
                            input.actor_kind,
                            input.channel,
                            input.action,
                            input.resource_type,
                            input.resource_uid,
                            input.resource_version,
                            input.summary,
                            input.batch_uid,
                            input.batch_success_count,
                            input.batch_failed_count,
                            items_json,
                            ts
                        ],
                    )?;
                    Ok(activity_uid)
                })())
            })
            .await
            .map_err(ActivityError::from)?
    }

    pub async fn list_activity(
        &self,
        actor_uid: &str,
        query: ActivityQuery,
    ) -> Result<Vec<ActivityRecord>, ActivityError> {
        let actor_uid = actor_uid.to_owned();
        let from_ms = query.date_from.as_deref().and_then(date_start_ms);
        let to_ms = query.date_to.as_deref().and_then(date_end_ms);
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<ActivityRecord>, ActivityError> {
                    let (effective_uid, is_agent) =
                        crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                    let is_root_i64 = i64::from(
                        !is_agent
                            && crate::authz::is_active_human_root_admin_conn(conn, &actor_uid)?,
                    );
                    // If project_uid specified, verify caller is root_admin or member of that project (else uniform 404!)
                    if let Some(ref puid) = query.project_uid
                        && !puid.trim().is_empty()
                    {
                        let visible: bool = conn
                            .query_row(
                                "SELECT 1 FROM projects p
                                 WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL
                                   AND (?3 = 1 OR EXISTS (
                                       SELECT 1 FROM project_memberships pm
                                       WHERE pm.project_id = p.id AND pm.subject_uid = ?1
                                   ))",
                                params![effective_uid, puid.trim(), is_root_i64],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if !visible {
                            return Err(ActivityError::NotFound);
                        }
                    }

                    let mut names: HashMap<String, String> = HashMap::new();
                    {
                        let mut ustmt = conn.prepare("SELECT user_uid, username_raw FROM users")?;
                        for r in ustmt.query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        })? {
                            let (u, n) = r?;
                            names.insert(u, n);
                        }
                        let mut astmt = conn.prepare("SELECT agent_uid, display_name FROM agents")?;
                        for r in astmt.query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        })? {
                            let (u, n) = r?;
                            names.insert(u, n);
                        }
                    }

                    let mut stmt = conn.prepare(
                        "SELECT a.activity_uid, a.project_uid, p.name, a.actor_uid, a.actor_kind,
                                a.channel, a.action, a.resource_type, a.resource_uid, a.resource_version,
                                a.summary, a.batch_uid, a.batch_success_count, a.batch_failed_count,
                                a.batch_items_json, a.created_at_ms
                         FROM activity_entries a
                         JOIN projects p ON p.id = a.project_id
                         WHERE p.deleted_at_ms IS NULL
                           AND (?2 = 1 OR EXISTS (
                               SELECT 1 FROM project_memberships pm
                               WHERE pm.project_id = a.project_id AND pm.subject_uid = ?1
                           ))
                         ORDER BY a.created_at_ms DESC, a.id DESC
                         LIMIT 200",
                    )?;
                    let all_rows = stmt
                        .query_map(params![effective_uid, is_root_i64], |r| {
                            let auid: String = r.get(3)?;
                            let items_str: String = r.get(14)?;
                            let batch_items: Vec<BatchActivityItem> =
                                serde_json::from_str(&items_str).unwrap_or_default();
                            Ok(ActivityRecord {
                                activity_uid: r.get(0)?,
                                project_uid: r.get(1)?,
                                project_name: r.get(2)?,
                                actor_display_name: names
                                    .get(&auid)
                                    .cloned()
                                    .unwrap_or_else(|| auid.clone()),
                                actor_uid: auid,
                                actor_kind: r.get(4)?,
                                channel: r.get(5)?,
                                action: r.get(6)?,
                                resource_type: r.get(7)?,
                                resource_uid: r.get(8)?,
                                resource_version: r.get(9)?,
                                summary: r.get(10)?,
                                batch_uid: r.get(11)?,
                                batch_success_count: r.get(12)?,
                                batch_failed_count: r.get(13)?,
                                batch_items,
                                created_at_ms: r.get(15)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;

                    let filtered = all_rows
                        .into_iter()
                        .filter(|rec| {
                            if let Some(ref puid) = query.project_uid
                                && !puid.trim().is_empty()
                                && rec.project_uid != puid.trim()
                            {
                                return false;
                            }
                            if let Some(ref au) = query.actor_uid
                                && !au.trim().is_empty()
                                && rec.actor_uid != au.trim()
                                && rec.actor_display_name != au.trim()
                            {
                                return false;
                            }
                            if let Some(ref act) = query.action
                                && !act.trim().is_empty()
                                && rec.action != act.trim()
                            {
                                return false;
                            }
                            if let Some(ref ch) = query.channel
                                && !ch.trim().is_empty()
                                && rec.channel != ch.trim()
                            {
                                return false;
                            }
                            if let Some(fm) = from_ms
                                && rec.created_at_ms < fm
                            {
                                return false;
                            }
                            if let Some(tm) = to_ms
                                && rec.created_at_ms > tm
                            {
                                return false;
                            }
                            true
                        })
                        .collect();

                    Ok(filtered)
                })())
            })
            .await
            .map_err(ActivityError::from)?
    }

    /// Root-admin-only security audit feed reading append-only `audit_logs` (T046).
    pub async fn list_security_audit(
        &self,
        is_root_admin: bool,
        query: AuditQuery,
    ) -> Result<Vec<SecurityAuditRecord>, ActivityError> {
        if !is_root_admin {
            return Err(ActivityError::Forbidden);
        }
        self.pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT id, request_id, actor_id, action, outcome, detail, created_at
                     FROM audit_logs
                     ORDER BY id DESC
                     LIMIT 200",
                )?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok(SecurityAuditRecord {
                            id: r.get(0)?,
                            request_id: r.get(1)?,
                            actor_id: r.get(2)?,
                            action: r.get(3)?,
                            outcome: r.get(4)?,
                            detail: r.get(5)?,
                            created_at: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let filtered = rows
                    .into_iter()
                    .filter(|rec| {
                        if let Some(ref act) = query.action
                            && !act.trim().is_empty()
                            && !rec.action.contains(act.trim())
                        {
                            return false;
                        }
                        if let Some(ref out) = query.outcome
                            && !out.trim().is_empty()
                            && rec.outcome != out.trim()
                        {
                            return false;
                        }
                        if let Some(ref actor) = query.actor_id
                            && !actor.trim().is_empty()
                            && rec.actor_id != actor.trim()
                        {
                            return false;
                        }
                        true
                    })
                    .collect();
                Ok(filtered)
            })
            .await
            .map_err(ActivityError::from)
    }
}
