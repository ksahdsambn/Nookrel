//! Commit-ordered SSE event hub, cursor replay/resync, and in-app notifications
//! (assign/mention/reply/takeover/cancel/due_reminder, aggregation, mute, email pref) (T044+).

use crate::db::DbPool;
use crate::fill_random;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::broadcast;

pub const EVENT_HUB_CAPACITY: usize = 64;
pub const MAX_CURSOR_GAP: i64 = 200;

#[derive(Debug, Error)]
pub enum NotificationError {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<crate::db::DbError> for NotificationError {
    fn from(e: crate::db::DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for NotificationError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamEventRecord {
    pub seq: i64,
    pub event_uid: String,
    pub project_id: Option<i64>,
    pub project_uid: Option<String>,
    pub target_user_uid: Option<String>,
    pub topic: String,
    pub payload_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationRecord {
    pub notif_uid: String,
    pub recipient_uid: String,
    pub project_uid: Option<String>,
    pub kind: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub actor_uid: String,
    pub group_key: String,
    pub aggregate_count: i64,
    pub title: String,
    pub detail: String,
    pub read: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationPrefs {
    pub muted: bool,
    pub email_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationInbox {
    pub unread_count: usize,
    pub latest_seq: i64,
    pub prefs: NotificationPrefs,
    pub notifications: Vec<NotificationRecord>,
}

#[derive(Debug, Clone)]
pub enum ReplayOutcome {
    Events(Vec<StreamEventRecord>),
    ResyncRequired { latest_seq: i64 },
}

#[derive(Debug, Clone)]
pub struct NotifyInput {
    pub recipient_uid: String,
    pub project_uid: Option<String>,
    pub kind: String, // assign | mention | reply | takeover | cancel | due_reminder
    pub resource_type: String,
    pub resource_uid: String,
    pub actor_uid: String,
    pub title: String,
    pub detail: String,
}

#[derive(Clone)]
pub struct NotificationService {
    pool: Arc<DbPool>,
    tx: broadcast::Sender<StreamEventRecord>,
    active_sse: Arc<AtomicUsize>,
}

fn gen_uid(prefix: &str) -> Result<String, NotificationError> {
    let mut buf = [0u8; 10];
    fill_random(&mut buf).map_err(|e| NotificationError::Db(e.to_string()))?;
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

fn now_utc_date_iso() -> String {
    let dt = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day()
    )
}

fn load_prefs_for_uid(
    conn: &Connection,
    user_uid: &str,
) -> Result<(Option<i64>, NotificationPrefs), NotificationError> {
    let row: Option<(i64, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT u.id, p.muted, p.email_enabled
             FROM users u
             LEFT JOIN user_notification_prefs p ON p.user_id = u.id
             WHERE u.user_uid = ?1",
            params![user_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        Some((uid, muted, email)) => Ok((
            Some(uid),
            NotificationPrefs {
                muted: muted.unwrap_or(0) != 0,
                email_enabled: email.unwrap_or(0) != 0,
            },
        )),
        None => Ok((
            None,
            NotificationPrefs {
                muted: false,
                email_enabled: false,
            },
        )),
    }
}

impl NotificationService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        let (tx, _) = broadcast::channel(EVENT_HUB_CAPACITY);
        Self {
            pool,
            tx,
            active_sse: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StreamEventRecord> {
        self.tx.subscribe()
    }

    pub fn inc_active_sse(&self) -> usize {
        self.active_sse.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn dec_active_sse(&self) -> usize {
        self.active_sse
            .fetch_sub(1, Ordering::SeqCst)
            .saturating_sub(1)
    }

    pub fn active_sse_count(&self) -> usize {
        self.active_sse.load(Ordering::SeqCst)
    }

    pub async fn latest_seq(&self) -> Result<i64, NotificationError> {
        self.pool
            .read(|conn| {
                let seq: i64 =
                    conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM stream_events", [], |r| {
                        r.get(0)
                    })?;
                Ok(seq)
            })
            .await
            .map_err(NotificationError::from)
    }

    /// Check if `actor_uid` is currently authorized to receive `ev` (checks live project membership & active user status).
    pub async fn can_user_receive_event(
        &self,
        actor_uid: &str,
        session_uid: &str,
        ev: &StreamEventRecord,
    ) -> Result<(bool, bool), NotificationError> {
        // Returns (session_still_valid, event_authorized)
        let actor_uid = actor_uid.to_owned();
        let session_uid = session_uid.to_owned();
        let target = ev.target_user_uid.clone();
        let proj_id = ev.project_id;
        let now = now_ms();
        self.pool
            .read(move |conn| {
                let sess_ok: bool = conn
                    .query_row(
                        "SELECT 1 FROM sessions s
                         JOIN users u ON u.id = s.user_id
                         WHERE s.session_uid = ?1 AND s.revoked_at_ms IS NULL AND s.expires_at_ms > ?2 AND u.status = 'active'",
                        params![session_uid, now],
                        |_| Ok(true),
                    )
                    .optional()?
                    .unwrap_or(false);
                if !sess_ok {
                    return Ok((false, false));
                }
                let (effective_uid, _) =
                    crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                if let Some(ref t) = target {
                    if t != &actor_uid && t != &effective_uid {
                        return Ok((true, false));
                    }
                    if let Some(pid) = proj_id {
                        let member: bool = conn
                            .query_row(
                                "SELECT 1 FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                                params![pid, effective_uid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        return Ok((true, member));
                    }
                    return Ok((true, true));
                }
                if let Some(pid) = proj_id {
                    let member: bool = conn
                        .query_row(
                            "SELECT 1 FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                            params![pid, effective_uid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    return Ok((true, member));
                }
                Ok((true, true))
            })
            .await
            .map_err(NotificationError::from)
    }

    /// Publish a commit-ordered stream event and broadcast it to live subscribers.
    pub async fn publish_stream_event(
        &self,
        project_uid: Option<String>,
        target_user_uid: Option<String>,
        topic: String,
        payload_json: String,
    ) -> Result<StreamEventRecord, NotificationError> {
        let tx_hub = self.tx.clone();
        let ev = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<StreamEventRecord, NotificationError> {
                    let project_id = if let Some(ref puid) = project_uid {
                        conn.query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1",
                            params![puid],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?
                    } else {
                        None
                    };
                    let event_uid = gen_uid("sevt")?;
                    let ts = now_ms();
                    conn.execute(
                        "INSERT INTO stream_events (event_uid, project_id, project_uid, target_user_uid, topic, payload_json, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            event_uid,
                            project_id,
                            project_uid,
                            target_user_uid,
                            topic,
                            payload_json,
                            ts
                        ],
                    )?;
                    let seq = conn.last_insert_rowid();
                    Ok(StreamEventRecord {
                        seq,
                        event_uid,
                        project_id,
                        project_uid,
                        target_user_uid,
                        topic,
                        payload_json,
                        created_at_ms: ts,
                    })
                })())
            })
            .await
            .map_err(NotificationError::from)??;
        let _ = tx_hub.send(ev.clone());
        Ok(ev)
    }

    /// Replay events strictly after `last_seq` for `actor_uid`, returning `ResyncRequired` if cursor is expired.
    pub async fn replay_from_cursor(
        &self,
        actor_uid: &str,
        last_seq: i64,
    ) -> Result<ReplayOutcome, NotificationError> {
        let actor_uid = actor_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<ReplayOutcome, NotificationError> {
                    let (min_seq, max_seq): (i64, i64) = conn.query_row(
                        "SELECT COALESCE(MIN(seq), 0), COALESCE(MAX(seq), 0) FROM stream_events",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    if last_seq > 0
                        && (last_seq < min_seq.saturating_sub(1) || max_seq - last_seq > MAX_CURSOR_GAP)
                    {
                        return Ok(ReplayOutcome::ResyncRequired { latest_seq: max_seq });
                    }
                    let (effective_uid, is_agent) =
                        crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                    let is_root_i64 = i64::from(
                        !is_agent
                            && crate::authz::is_active_human_root_admin_conn(conn, &actor_uid)?,
                    );
                    let mut stmt = conn.prepare(
                        "SELECT e.seq, e.event_uid, e.project_id, e.project_uid, e.target_user_uid,
                                e.topic, e.payload_json, e.created_at_ms
                         FROM stream_events e
                         WHERE e.seq > ?1
                           AND (
                               ((e.target_user_uid = ?2 OR e.target_user_uid = ?3) AND (?4 = 1 OR e.project_id IS NULL OR EXISTS (
                                   SELECT 1 FROM project_memberships pm WHERE pm.project_id = e.project_id AND pm.subject_uid = ?3
                               )))
                               OR
                               (e.target_user_uid IS NULL AND (?4 = 1 OR e.project_id IS NULL OR EXISTS (
                                   SELECT 1 FROM project_memberships pm WHERE pm.project_id = e.project_id AND pm.subject_uid = ?3
                               )))
                           )
                         ORDER BY e.seq ASC",
                    )?;
                    let rows = stmt
                        .query_map(params![last_seq, actor_uid, effective_uid, is_root_i64], |r| {
                            Ok(StreamEventRecord {
                                seq: r.get(0)?,
                                event_uid: r.get(1)?,
                                project_id: r.get(2)?,
                                project_uid: r.get(3)?,
                                target_user_uid: r.get(4)?,
                                topic: r.get(5)?,
                                payload_json: r.get(6)?,
                                created_at_ms: r.get(7)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(ReplayOutcome::Events(rows))
                })())
            })
            .await
            .map_err(NotificationError::from)?
    }

    /// Create or aggregate an in-app notification, respect mute/email preference, and publish SSE event.
    /// Skips self-notifications where `recipient_uid == actor_uid`.
    pub async fn notify(
        &self,
        input: NotifyInput,
    ) -> Result<Option<NotificationRecord>, NotificationError> {
        self.notify_inner(input, false).await
    }

    /// Create or aggregate an in-app notification even when `recipient_uid == actor_uid`
    /// (used for solo-admin / self-initiated built-in AI pending-approval notifications).
    pub async fn notify_allow_self(
        &self,
        input: NotifyInput,
    ) -> Result<Option<NotificationRecord>, NotificationError> {
        self.notify_inner(input, true).await
    }

    async fn notify_inner(
        &self,
        input: NotifyInput,
        allow_self: bool,
    ) -> Result<Option<NotificationRecord>, NotificationError> {
        if input.recipient_uid.trim().is_empty()
            || (!allow_self && input.recipient_uid == input.actor_uid)
        {
            return Ok(None);
        }
        let tx_hub = self.tx.clone();
        let (rec, ev) = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<(NotificationRecord, StreamEventRecord), NotificationError> {
                    let tx = conn.transaction()?;
                    let project_id = if let Some(ref puid) = input.project_uid {
                        tx.query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1",
                            params![puid],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?
                    } else {
                        None
                    };
                    let (_, prefs) = load_prefs_for_uid(&tx, &input.recipient_uid)?;
                    let group_key = format!(
                        "{}:{}:{}",
                        input.kind, input.resource_type, input.resource_uid
                    );
                    let ts = now_ms();

                    // Aggregate with existing unread notification sharing (recipient_uid, group_key)
                    let existing: Option<(i64, String, i64, i64)> = tx
                        .query_row(
                            "SELECT id, notif_uid, aggregate_count, created_at_ms
                             FROM notifications
                             WHERE recipient_uid = ?1 AND group_key = ?2 AND read_at_ms IS NULL
                             ORDER BY id DESC LIMIT 1",
                            params![input.recipient_uid, group_key],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;

                    let (notif_uid, agg_count, created_at_ms) = if let Some((nid, nuid, cnt, cat)) = existing {
                        let next_cnt = cnt + 1;
                        tx.execute(
                            "UPDATE notifications SET aggregate_count = ?1, title = ?2, detail = ?3, actor_uid = ?4, updated_at_ms = ?5 WHERE id = ?6",
                            params![next_cnt, input.title, input.detail, input.actor_uid, ts, nid],
                        )?;
                        (nuid, next_cnt, cat)
                    } else {
                        let nuid = gen_uid("ntf")?;
                        tx.execute(
                            "INSERT INTO notifications (
                                notif_uid, recipient_uid, project_id, project_uid, kind,
                                resource_type, resource_uid, actor_uid, group_key, aggregate_count,
                                title, detail, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?11, ?12, ?12)",
                            params![
                                nuid,
                                input.recipient_uid,
                                project_id,
                                input.project_uid,
                                input.kind,
                                input.resource_type,
                                input.resource_uid,
                                input.actor_uid,
                                group_key,
                                input.title,
                                input.detail,
                                ts
                            ],
                        )?;
                        (nuid, 1, ts)
                    };

                    // Mute strictly suppresses email delivery!
                    if !prefs.muted && prefs.email_enabled {
                        tx.execute(
                            "INSERT INTO notification_email_outbox (notif_uid, recipient_uid, subject, status, created_at_ms)
                             VALUES (?1, ?2, ?3, 'queued', ?4)",
                            params![notif_uid, input.recipient_uid, input.title, ts],
                        )?;
                    }

                    let rec = NotificationRecord {
                        notif_uid: notif_uid.clone(),
                        recipient_uid: input.recipient_uid.clone(),
                        project_uid: input.project_uid.clone(),
                        kind: input.kind.clone(),
                        resource_type: input.resource_type.clone(),
                        resource_uid: input.resource_uid.clone(),
                        actor_uid: input.actor_uid.clone(),
                        group_key,
                        aggregate_count: agg_count,
                        title: input.title.clone(),
                        detail: input.detail.clone(),
                        read: false,
                        created_at_ms,
                        updated_at_ms: ts,
                    };

                    let payload_json = serde_json::to_string(&rec)
                        .map_err(|e| NotificationError::Db(e.to_string()))?;
                    let event_uid = gen_uid("sevt")?;
                    tx.execute(
                        "INSERT INTO stream_events (event_uid, project_id, project_uid, target_user_uid, topic, payload_json, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, 'notification.created', ?5, ?6)",
                        params![
                            event_uid,
                            project_id,
                            input.project_uid,
                            input.recipient_uid,
                            payload_json,
                            ts
                        ],
                    )?;
                    let seq = tx.last_insert_rowid();
                    let ev = StreamEventRecord {
                        seq,
                        event_uid,
                        project_id,
                        project_uid: input.project_uid,
                        target_user_uid: Some(input.recipient_uid),
                        topic: "notification.created".to_owned(),
                        payload_json,
                        created_at_ms: ts,
                    };
                    tx.commit()?;
                    Ok((rec, ev))
                })())
            })
            .await
            .map_err(NotificationError::from)??;
        let _ = tx_hub.send(ev);
        Ok(Some(rec))
    }

    pub async fn list_inbox(
        &self,
        actor_uid: &str,
    ) -> Result<NotificationInbox, NotificationError> {
        let actor_uid = actor_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<NotificationInbox, NotificationError> {
                    let (_, prefs) = load_prefs_for_uid(conn, &actor_uid)?;
                    let (effective_uid, is_agent) =
                        crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                    let is_root_i64 = i64::from(
                        !is_agent
                            && crate::authz::is_active_human_root_admin_conn(conn, &actor_uid)?,
                    );
                    let latest_seq: i64 = conn.query_row(
                        "SELECT COALESCE(MAX(seq), 0) FROM stream_events",
                        [],
                        |r| r.get(0),
                    )?;
                    let mut stmt = conn.prepare(
                        "SELECT notif_uid, recipient_uid, project_uid, kind, resource_type, resource_uid,
                                actor_uid, group_key, aggregate_count, title, detail,
                                read_at_ms IS NOT NULL, created_at_ms, updated_at_ms
                         FROM notifications n
                         WHERE (n.recipient_uid = ?1 OR n.recipient_uid = ?2)
                           AND (?3 = 1 OR n.project_id IS NULL OR EXISTS (
                               SELECT 1 FROM project_memberships pm WHERE pm.project_id = n.project_id AND pm.subject_uid = ?2
                           ))
                         ORDER BY n.updated_at_ms DESC, n.id DESC
                         LIMIT 100",
                    )?;
                    let notifications = stmt
                        .query_map(params![actor_uid, effective_uid, is_root_i64], |r| {
                            Ok(NotificationRecord {
                                notif_uid: r.get(0)?,
                                recipient_uid: r.get(1)?,
                                project_uid: r.get(2)?,
                                kind: r.get(3)?,
                                resource_type: r.get(4)?,
                                resource_uid: r.get(5)?,
                                actor_uid: r.get(6)?,
                                group_key: r.get(7)?,
                                aggregate_count: r.get(8)?,
                                title: r.get(9)?,
                                detail: r.get(10)?,
                                read: r.get(11)?,
                                created_at_ms: r.get(12)?,
                                updated_at_ms: r.get(13)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    let unread_count = notifications.iter().filter(|n| !n.read).count();
                    Ok(NotificationInbox {
                        unread_count,
                        latest_seq,
                        prefs,
                        notifications,
                    })
                })())
            })
            .await
            .map_err(NotificationError::from)?
    }

    pub async fn mark_read(
        &self,
        actor_uid: &str,
        notif_uid: &str,
    ) -> Result<(), NotificationError> {
        let actor_uid = actor_uid.to_owned();
        let notif_uid = notif_uid.to_owned();
        self.pool
            .write(move |conn| {
                let ts = now_ms();
                let (effective_uid, _) =
                    crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                let n = conn.execute(
                    "UPDATE notifications SET read_at_ms = COALESCE(read_at_ms, ?1) WHERE recipient_uid IN (?2, ?3) AND notif_uid = ?4",
                    params![ts, actor_uid, effective_uid, notif_uid],
                )?;
                if n == 0 {
                    return Ok(Err(NotificationError::NotFound));
                }
                Ok(Ok(()))
            })
            .await
            .map_err(NotificationError::from)?
    }

    pub async fn mark_all_read(&self, actor_uid: &str) -> Result<usize, NotificationError> {
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let ts = now_ms();
                let (effective_uid, _) =
                    crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                let n = conn.execute(
                    "UPDATE notifications SET read_at_ms = ?1 WHERE recipient_uid IN (?2, ?3) AND read_at_ms IS NULL",
                    params![ts, actor_uid, effective_uid],
                )?;
                Ok(n)
            })
            .await
            .map_err(NotificationError::from)
    }

    pub async fn update_prefs(
        &self,
        user_id: i64,
        muted: bool,
        email_enabled: bool,
    ) -> Result<NotificationPrefs, NotificationError> {
        self.pool
            .write(move |conn| {
                let ts = now_ms();
                conn.execute(
                    "INSERT INTO user_notification_prefs (user_id, muted, email_enabled, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(user_id) DO UPDATE SET
                        muted = excluded.muted,
                        email_enabled = excluded.email_enabled,
                        updated_at_ms = excluded.updated_at_ms",
                    params![user_id, i64::from(muted), i64::from(email_enabled), ts],
                )?;
                Ok(NotificationPrefs {
                    muted,
                    email_enabled,
                })
            })
            .await
            .map_err(NotificationError::from)
    }

    /// Generate due_reminder notifications for non-cancelled, non-done tasks due <= through_date.
    pub async fn dispatch_due_reminders(
        &self,
        project_uid: &str,
        actor_uid: &str,
        through_date: Option<String>,
    ) -> Result<usize, NotificationError> {
        let project_uid_owned = project_uid.to_owned();
        let actor_uid_owned = actor_uid.to_owned();
        let through = match through_date {
            Some(d) if d.trim().len() >= 10 => d.trim()[..10].to_owned(),
            _ => now_utc_date_iso(),
        };
        let targets: Vec<(String, String, String)> = self
            .pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<(String, String, String)>, NotificationError> {
                    let proj_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![project_uid_owned],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let proj_id = proj_id.ok_or(NotificationError::NotFound)?;
                    let (_, _, role) = crate::authz::resolve_effective_project_role(
                        conn,
                        proj_id,
                        &actor_uid_owned,
                    )?;
                    if role.is_none() {
                        return Err(NotificationError::NotFound);
                    }
                    let mut stmt = conn.prepare(
                        "SELECT task_uid, title, assignee_uid
                         FROM tasks
                         WHERE project_id = ?1
                           AND deleted_at_ms IS NULL
                           AND is_cancelled = 0
                           AND status != 'done'
                           AND assignee_uid IS NOT NULL
                           AND assignee_kind = 'human'
                           AND due_date IS NOT NULL
                           AND substr(due_date, 1, 10) <= ?2",
                    )?;
                    let rows = stmt
                        .query_map(params![proj_id, through], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })())
            })
            .await
            .map_err(NotificationError::from)??;

        let mut sent = 0usize;
        for (tuid, title, recipient_uid) in targets {
            let _ = self
                .notify(NotifyInput {
                    recipient_uid,
                    project_uid: Some(project_uid.to_owned()),
                    kind: "due_reminder".to_owned(),
                    resource_type: "task".to_owned(),
                    resource_uid: tuid,
                    actor_uid: "system".to_owned(),
                    title,
                    detail: "due_reminder".to_owned(),
                })
                .await?;
            sent += 1;
        }
        Ok(sent)
    }

    /// Count queued notification emails for a recipient (used by tests to verify mute suppresses email!).
    pub async fn count_queued_emails(&self, recipient_uid: &str) -> Result<i64, NotificationError> {
        let r = recipient_uid.to_owned();
        self.pool
            .read(move |conn| {
                let c: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM notification_email_outbox WHERE recipient_uid = ?1",
                    params![r],
                    |row| row.get(0),
                )?;
                Ok(c)
            })
            .await
            .map_err(NotificationError::from)
    }
}
