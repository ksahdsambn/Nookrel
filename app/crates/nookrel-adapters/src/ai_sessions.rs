//! Private AI Sessions, Pre-Call Disclosure, Controlled Outbound Filtering,
//! Revocation Guard & Personal Workbench Feed (T114).

use crate::ai_context::{
    AiContextError, AiContextService, ResolveAiContextInput, SelectedResourceInput,
};
use crate::ai_models::{AiModelError, AiModelRecord, AiModelService};
use crate::ai_runtime::{
    AiModelRunRecord, AiRuntimeError, AiRuntimeService, PreparedStreamRun, StreamRunInput,
};
use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, RedactionMode, SubjectKind, can_access_field,
    redact_record_for_channel,
};
use crate::tables::{TableError, load_fields_for_table};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const ALLOWED_PURPOSES: &[&str] = &["chat", "vision", "embedding", "automation"];
const MAX_NARROWED_TEXT_CHARS: usize = 1500;
const MAX_NARROWED_TABLE_ROWS: usize = 20;
const MAX_HISTORY_TURNS_IN_SYSTEM: usize = 6;
const MAX_HISTORY_MSG_CHARS: usize = 600;

#[derive(Debug, Error)]
pub enum AiSessionError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("cross-project forbidden: {0}")]
    CrossProjectForbidden(String),
    #[error("outbound policy denied: {0}")]
    OutboundPolicyDenied(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("model error: {0}")]
    Model(#[from] AiModelError),
    #[error("runtime error: {0}")]
    Runtime(#[from] AiRuntimeError),
    #[error("context error: {0}")]
    Context(#[from] AiContextError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSessionSummary {
    pub session_uid: String,
    pub owner_uid: String,
    pub project_uid: String,
    pub extra_project_uids: Vec<String>,
    pub title: String,
    pub model_uid: Option<String>,
    pub purpose: String,
    pub visibility: String,
    pub draft_text: String,
    pub status: String,
    pub message_count: i64,
    pub reference_count: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSessionMessageRecord {
    pub message_uid: String,
    pub session_uid: String,
    pub role: String,
    pub content: String,
    pub status: String,
    pub error_code: String,
    pub model_uid: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub request_locale: String,
    pub disclosure_snapshot: Value,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSessionReferenceRecord {
    pub ref_uid: String,
    pub session_uid: String,
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub source_version: String,
    pub selection_json: Value,
    pub included: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSessionDetail {
    pub session_uid: String,
    pub owner_uid: String,
    pub project_uid: String,
    pub extra_project_uids: Vec<String>,
    pub title: String,
    pub model_uid: Option<String>,
    pub purpose: String,
    pub visibility: String,
    pub draft_text: String,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub messages: Vec<AiSessionMessageRecord>,
    pub references: Vec<AiSessionReferenceRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachReferenceInput {
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    #[serde(default)]
    pub source_version: Option<String>,
    #[serde(default)]
    pub selection_json: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateAiSessionInput {
    pub project_uid: String,
    #[serde(default)]
    pub extra_project_uids: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model_uid: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default)]
    pub draft_text: Option<String>,
    #[serde(default)]
    pub references: Vec<AttachReferenceInput>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateAiSessionInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub draft_text: Option<String>,
    #[serde(default)]
    pub model_uid: Option<String>,
    #[serde(default)]
    pub extra_project_uids: Option<Vec<String>>,
    #[serde(default)]
    pub add_references: Vec<AttachReferenceInput>,
    #[serde(default)]
    pub remove_ref_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisclosureReferenceItem {
    pub ref_uid: String,
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub source_version: String,
    pub selection_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreCallDisclosure {
    pub recipient_host: String,
    pub purpose: String,
    pub project_uid: String,
    pub extra_project_uids: Vec<String>,
    pub model_uid: String,
    pub model_name: String,
    pub adapter_kind: String,
    pub scope_summary: String,
    pub included_references: Vec<DisclosureReferenceItem>,
    pub stripped_fields_policy_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendMessageInput {
    pub prompt: String,
    #[serde(default)]
    pub output_locale: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendMessageResult {
    pub user_message: AiSessionMessageRecord,
    pub assistant_message: AiSessionMessageRecord,
    pub run: AiModelRunRecord,
    pub disclosure: PreCallDisclosure,
    pub partial_or_missing_notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContinueSessionInput {
    #[serde(default)]
    pub output_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContinueSessionResult {
    pub assistant_message: AiSessionMessageRecord,
    pub run: AiModelRunRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceSourceView {
    pub ref_uid: String,
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub source_version: String,
    pub live_version: String,
    pub title: String,
    pub content: Value,
}

struct SessionRow {
    session_uid: String,
    owner_uid: String,
    project_uid: String,
    extra_project_uids: Vec<String>,
    title: String,
    model_uid: Option<String>,
    purpose: String,
    visibility: String,
    draft_text: String,
    status: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

struct ActiveRunGuard {
    map: Arc<Mutex<HashMap<String, String>>>,
    session_uid: String,
    run_uid: String,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock()
            && guard.get(&self.session_uid).is_some_and(|r| r == &self.run_uid)
        {
            guard.remove(&self.session_uid);
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> Result<String, AiSessionError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes)
        .map_err(|e| AiSessionError::InvalidInput(format!("entropy unavailable: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn extract_host_from_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed
            .split(']')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    } else if let Some((h, _port)) = authority.rsplit_once(':') {
        h.trim().to_ascii_lowercase()
    } else {
        authority.trim().to_ascii_lowercase()
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let count = text.chars().count();
    if count <= max_chars {
        (text.to_owned(), false)
    } else {
        let truncated: String = text.chars().take(max_chars).collect();
        (truncated, true)
    }
}

fn normalize_extra_project_uids(primary: &str, extras: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in extras {
        let trimmed = raw.trim().to_owned();
        if !trimmed.is_empty() && trimmed != primary && seen.insert(trimmed.clone()) {
            out.push(trimmed);
        }
    }
    out
}

#[derive(Clone)]
pub struct AiSessionService {
    pool: Arc<DbPool>,
    ai_models: AiModelService,
    ai_runtime: AiRuntimeService,
    ai_context: AiContextService,
    active_session_runs: Arc<Mutex<HashMap<String, String>>>,
}

impl AiSessionService {
    pub fn new(
        pool: Arc<DbPool>,
        ai_models: AiModelService,
        ai_runtime: AiRuntimeService,
        ai_context: AiContextService,
    ) -> Self {
        Self {
            pool,
            ai_models,
            ai_runtime,
            ai_context,
            active_session_runs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn project_exists(&self, project_uid: &str) -> Result<bool, AiSessionError> {
        let puid = project_uid.trim().to_owned();
        if puid.is_empty() {
            return Ok(false);
        }
        let found = self
            .pool
            .read(move |conn| {
                let id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        [&puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(id.is_some())
            })
            .await?;
        Ok(found)
    }

    async fn check_project_membership(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
    ) -> Result<bool, AiSessionError> {
        if !self.project_exists(project_uid).await? {
            return Ok(false);
        }
        if is_root_admin {
            return Ok(true);
        }
        Ok(self.ai_context.is_project_member(actor_uid, project_uid).await?)
    }

    async fn load_session_row_owner_only(
        &self,
        actor_uid: &str,
        request_id: &str,
        session_uid: &str,
    ) -> Result<SessionRow, AiSessionError> {
        let suid = session_uid.trim().to_owned();
        let row = self
            .pool
            .read(move |conn| {
                let rec = conn
                    .query_row(
                        "SELECT session_uid, owner_uid, project_uid, extra_project_uids_json,
                                title, model_uid, purpose, visibility, draft_text, status,
                                created_at_ms, updated_at_ms
                         FROM ai_sessions
                         WHERE session_uid = ?1",
                        [&suid],
                        |r| {
                            let extra_json: String = r.get(3)?;
                            Ok(SessionRow {
                                session_uid: r.get(0)?,
                                owner_uid: r.get(1)?,
                                project_uid: r.get(2)?,
                                extra_project_uids: serde_json::from_str(&extra_json)
                                    .unwrap_or_default(),
                                title: r.get(4)?,
                                model_uid: r.get(5)?,
                                purpose: r.get(6)?,
                                visibility: r.get(7)?,
                                draft_text: r.get(8)?,
                                status: r.get(9)?,
                                created_at_ms: r.get(10)?,
                                updated_at_ms: r.get(11)?,
                            })
                        },
                    )
                    .optional()?;
                Ok(rec)
            })
            .await?;

        let Some(session) = row else {
            return Err(AiSessionError::NotFound(format!(
                "ai session not found: {session_uid}"
            )));
        };

        // Strict private session isolation: EVEN root_admin or same-project members
        // cannot view or mutate another user's private AI session.
        if session.owner_uid != actor_uid {
            self.audit_denied(
                actor_uid,
                request_id,
                "ai.session.private_access",
                &format!("session_uid={} reason=not_owner", session.session_uid),
            )
            .await;
            return Err(AiSessionError::Forbidden(
                "private AI session is only accessible to its owner".to_owned(),
            ));
        }

        Ok(session)
    }

    async fn load_session_messages(
        &self,
        session_uid: &str,
    ) -> Result<Vec<AiSessionMessageRecord>, AiSessionError> {
        let suid = session_uid.to_owned();
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT message_uid, session_uid, role, content, status, error_code,
                            model_uid, input_tokens, output_tokens, request_locale,
                            disclosure_snapshot_json, created_at_ms
                     FROM ai_messages
                     WHERE session_uid = ?1
                     ORDER BY id ASC",
                )?;
                let mapped = stmt.query_map([&suid], |r| {
                    let disc_json: String = r.get(10)?;
                    Ok(AiSessionMessageRecord {
                        message_uid: r.get(0)?,
                        session_uid: r.get(1)?,
                        role: r.get(2)?,
                        content: r.get(3)?,
                        status: r.get(4)?,
                        error_code: r.get(5)?,
                        model_uid: r.get(6)?,
                        input_tokens: r.get(7)?,
                        output_tokens: r.get(8)?,
                        request_locale: r.get(9)?,
                        disclosure_snapshot: serde_json::from_str(&disc_json)
                            .unwrap_or_else(|_| json!({})),
                        created_at_ms: r.get(11)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    async fn load_session_references(
        &self,
        session_uid: &str,
        included_only: bool,
    ) -> Result<Vec<AiSessionReferenceRecord>, AiSessionError> {
        let suid = session_uid.to_owned();
        let rows = self
            .pool
            .read(move |conn| {
                let sql = if included_only {
                    "SELECT ref_uid, session_uid, project_uid, resource_type, resource_uid,
                            source_version, selection_json, included, created_at_ms
                     FROM ai_session_references
                     WHERE session_uid = ?1 AND included = 1
                     ORDER BY id ASC"
                } else {
                    "SELECT ref_uid, session_uid, project_uid, resource_type, resource_uid,
                            source_version, selection_json, included, created_at_ms
                     FROM ai_session_references
                     WHERE session_uid = ?1
                     ORDER BY id ASC"
                };
                let mut stmt = conn.prepare(sql)?;
                let mapped = stmt.query_map([&suid], |r| {
                    let sel_json: String = r.get(6)?;
                    let inc: i64 = r.get(7)?;
                    Ok(AiSessionReferenceRecord {
                        ref_uid: r.get(0)?,
                        session_uid: r.get(1)?,
                        project_uid: r.get(2)?,
                        resource_type: r.get(3)?,
                        resource_uid: r.get(4)?,
                        source_version: r.get(5)?,
                        selection_json: serde_json::from_str(&sel_json)
                            .unwrap_or_else(|_| json!({})),
                        included: inc != 0,
                        created_at_ms: r.get(8)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    async fn build_session_detail(
        &self,
        row: SessionRow,
    ) -> Result<AiSessionDetail, AiSessionError> {
        let messages = self.load_session_messages(&row.session_uid).await?;
        let references = self.load_session_references(&row.session_uid, false).await?;
        Ok(AiSessionDetail {
            session_uid: row.session_uid,
            owner_uid: row.owner_uid,
            project_uid: row.project_uid,
            extra_project_uids: row.extra_project_uids,
            title: row.title,
            model_uid: row.model_uid,
            purpose: row.purpose,
            visibility: row.visibility,
            draft_text: row.draft_text,
            status: row.status,
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            messages,
            references,
        })
    }

    /// List ONLY private AI sessions owned by `actor_uid`, ordered by `updated_at_ms DESC`.
    pub async fn list_sessions(
        &self,
        actor_uid: &str,
        project_uid: Option<&str>,
    ) -> Result<Vec<AiSessionSummary>, AiSessionError> {
        let owner = actor_uid.to_owned();
        let proj_filter = project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let rows = self
            .pool
            .read(move |conn| {
                let mut out = Vec::new();
                if let Some(puid) = proj_filter {
                    let mut stmt = conn.prepare(
                        "SELECT s.session_uid, s.owner_uid, s.project_uid, s.extra_project_uids_json,
                                s.title, s.model_uid, s.purpose, s.visibility, s.draft_text, s.status,
                                (SELECT COUNT(*) FROM ai_messages m WHERE m.session_uid = s.session_uid),
                                (SELECT COUNT(*) FROM ai_session_references r WHERE r.session_uid = s.session_uid AND r.included = 1),
                                s.created_at_ms, s.updated_at_ms
                         FROM ai_sessions s
                         WHERE s.owner_uid = ?1 AND s.project_uid = ?2
                         ORDER BY s.updated_at_ms DESC, s.id DESC",
                    )?;
                    let mapped = stmt.query_map(params![owner, puid], map_session_summary)?;
                    for item in mapped {
                        out.push(item?);
                    }
                } else {
                    let mut stmt = conn.prepare(
                        "SELECT s.session_uid, s.owner_uid, s.project_uid, s.extra_project_uids_json,
                                s.title, s.model_uid, s.purpose, s.visibility, s.draft_text, s.status,
                                (SELECT COUNT(*) FROM ai_messages m WHERE m.session_uid = s.session_uid),
                                (SELECT COUNT(*) FROM ai_session_references r WHERE r.session_uid = s.session_uid AND r.included = 1),
                                s.created_at_ms, s.updated_at_ms
                         FROM ai_sessions s
                         WHERE s.owner_uid = ?1
                         ORDER BY s.updated_at_ms DESC, s.id DESC",
                    )?;
                    let mapped = stmt.query_map(params![owner], map_session_summary)?;
                    for item in mapped {
                        out.push(item?);
                    }
                }
                Ok(out)
            })
            .await?;

        Ok(rows)
    }

    async fn resolve_live_version(
        &self,
        project_uid: &str,
        resource_type: &str,
        resource_uid: &str,
    ) -> Result<Option<String>, AiSessionError> {
        let puid = project_uid.trim().to_owned();
        let rtype = resource_type.trim().to_ascii_lowercase();
        let ruid = resource_uid.trim().to_owned();
        let ver = self
            .pool
            .read(move |conn| {
                let res: Option<i64> = match rtype.as_str() {
                    "doc" | "document" | "doc_document" => conn
                        .query_row(
                            "SELECT d.current_version
                             FROM doc_documents d
                             JOIN projects p ON p.id = d.project_id
                             WHERE d.doc_uid = ?1 AND p.project_uid = ?2
                               AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                            params![ruid, puid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    "task" => conn
                        .query_row(
                            "SELECT t.version
                             FROM tasks t
                             JOIN projects p ON p.id = t.project_id
                             WHERE t.task_uid = ?1 AND p.project_uid = ?2
                               AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                            params![ruid, puid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    "table_record" | "record" | "tbl_record" => conn
                        .query_row(
                            "SELECT r.version
                             FROM tbl_records r
                             JOIN tbl_tables t ON t.id = r.table_id
                             JOIN projects p ON p.id = t.project_id
                             WHERE r.record_uid = ?1 AND p.project_uid = ?2
                               AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL
                               AND p.deleted_at_ms IS NULL",
                            params![ruid, puid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    "table" | "tbl_table" => conn
                        .query_row(
                            "SELECT t.schema_version
                             FROM tbl_tables t
                             JOIN projects p ON p.id = t.project_id
                             WHERE t.table_uid = ?1 AND p.project_uid = ?2
                               AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                            params![ruid, puid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    "file" => conn
                        .query_row(
                            "SELECT f.current_version
                             FROM files f
                             JOIN projects p ON p.id = f.project_id
                             WHERE f.file_uid = ?1 AND p.project_uid = ?2
                               AND f.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                            params![ruid, puid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    "workbook" | "wb_workbook" => conn
                        .query_row(
                            "SELECT w.current_version
                             FROM wb_workbooks w
                             JOIN projects p ON p.id = w.project_id
                             WHERE w.workbook_uid = ?1 AND p.project_uid = ?2
                               AND w.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                            params![ruid, puid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    _ => None,
                };
                Ok(res.map(|v| v.to_string()))
            })
            .await?;
        Ok(ver)
    }

    /// Create a new private AI session for `actor_uid`, verifying membership in primary & extra projects.
    pub async fn create_session(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        input: CreateAiSessionInput,
    ) -> Result<AiSessionDetail, AiSessionError> {
        let project_uid = input.project_uid.trim().to_owned();
        if project_uid.is_empty() {
            return Err(AiSessionError::InvalidInput(
                "project_uid is required".to_owned(),
            ));
        }
        if !self.project_exists(&project_uid).await? {
            return Err(AiSessionError::NotFound(format!(
                "project not found: {project_uid}"
            )));
        }
        if !self
            .check_project_membership(actor_uid, is_root_admin, &project_uid)
            .await?
        {
            self.audit_denied(
                actor_uid,
                request_id,
                "ai.session.create",
                &format!("project_uid={project_uid} reason=not_member"),
            )
            .await;
            return Err(AiSessionError::Forbidden(
                "project membership required to create AI session".to_owned(),
            ));
        }

        let extra_project_uids =
            normalize_extra_project_uids(&project_uid, input.extra_project_uids);
        for extra in &extra_project_uids {
            if !self
                .check_project_membership(actor_uid, is_root_admin, extra)
                .await?
            {
                self.audit_denied(
                    actor_uid,
                    request_id,
                    "ai.session.create",
                    &format!("project_uid={project_uid} extra_project_uid={extra} reason=cross_project_forbidden"),
                )
                .await;
                return Err(AiSessionError::CrossProjectForbidden(format!(
                    "actor lacks membership in extra project: {extra}"
                )));
            }
        }

        let purpose = input
            .purpose
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("chat")
            .to_owned();
        if !ALLOWED_PURPOSES.contains(&purpose.as_str()) {
            return Err(AiSessionError::InvalidInput(format!(
                "invalid purpose: {purpose}"
            )));
        }

        let title = input
            .title
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let model_uid = input
            .model_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let draft_text = input.draft_text.unwrap_or_default();

        let mut allowed_projects = BTreeSet::new();
        allowed_projects.insert(project_uid.clone());
        for extra in &extra_project_uids {
            allowed_projects.insert(extra.clone());
        }

        let mut prepared_refs = Vec::with_capacity(input.references.len());
        for r in input.references {
            let rp = r.project_uid.trim().to_owned();
            let rt = r.resource_type.trim().to_owned();
            let ru = r.resource_uid.trim().to_owned();
            if rp.is_empty() || rt.is_empty() || ru.is_empty() {
                return Err(AiSessionError::InvalidInput(
                    "reference project_uid, resource_type, and resource_uid are required"
                        .to_owned(),
                ));
            }
            if !allowed_projects.contains(&rp) {
                return Err(AiSessionError::CrossProjectForbidden(format!(
                    "reference project '{rp}' is not in session scope"
                )));
            }
            let src_ver = match r
                .source_version
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(v) => v.to_owned(),
                None => self
                    .resolve_live_version(&rp, &rt, &ru)
                    .await?
                    .unwrap_or_else(|| "1".to_owned()),
            };
            let sel_json = serde_json::to_string(&r.selection_json.unwrap_or_else(|| json!({})))
                .unwrap_or_else(|_| "{}".to_owned());
            let ref_uid = gen_uid("ref")?;
            prepared_refs.push((ref_uid, rp, rt, ru, src_ver, sel_json));
        }

        let session_uid = gen_uid("ses")?;
        let now = now_ms();
        let extra_json =
            serde_json::to_string(&extra_project_uids).unwrap_or_else(|_| "[]".to_owned());
        let owner = actor_uid.to_owned();
        let suid_db = session_uid.clone();
        let puid_db = project_uid.clone();
        let title_db = title.clone();
        let model_db = model_uid.clone();
        let purpose_db = purpose.clone();
        let draft_db = draft_text.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_sessions (
                        session_uid, owner_uid, project_uid, extra_project_uids_json,
                        title, model_uid, purpose, visibility, draft_text, status,
                        created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4,
                        ?5, ?6, ?7, 'private', ?8, 'active',
                        ?9, ?9
                     )",
                    params![
                        suid_db,
                        owner,
                        puid_db,
                        extra_json,
                        title_db,
                        model_db,
                        purpose_db,
                        draft_db,
                        now
                    ],
                )?;
                for (ref_uid, rp, rt, ru, src_ver, sel_json) in prepared_refs {
                    tx.execute(
                        "INSERT INTO ai_session_references (
                            ref_uid, session_uid, project_uid, resource_type, resource_uid,
                            source_version, selection_json, included, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
                        params![ref_uid, suid_db, rp, rt, ru, src_ver, sel_json, now],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;

        let row = self
            .load_session_row_owner_only(actor_uid, request_id, &session_uid)
            .await?;
        self.build_session_detail(row).await
    }

    /// Get private AI session detail (strictly owner-only).
    pub async fn get_session(
        &self,
        actor_uid: &str,
        request_id: &str,
        session_uid: &str,
    ) -> Result<AiSessionDetail, AiSessionError> {
        let row = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;
        self.build_session_detail(row).await
    }

    /// Update private AI session metadata, draft, extra projects, and references (owner-only).
    /// Removing references via `remove_ref_uids` marks `included = 0` so they are NEVER sent to the model.
    pub async fn update_session(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        session_uid: &str,
        input: UpdateAiSessionInput,
    ) -> Result<AiSessionDetail, AiSessionError> {
        let row = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;

        let next_extra = if let Some(extras) = input.extra_project_uids {
            let normalized = normalize_extra_project_uids(&row.project_uid, extras);
            for extra in &normalized {
                if !self
                    .check_project_membership(actor_uid, is_root_admin, extra)
                    .await?
                {
                    return Err(AiSessionError::CrossProjectForbidden(format!(
                        "actor lacks membership in extra project: {extra}"
                    )));
                }
            }
            normalized
        } else {
            row.extra_project_uids.clone()
        };

        let mut allowed_projects = BTreeSet::new();
        allowed_projects.insert(row.project_uid.clone());
        for extra in &next_extra {
            allowed_projects.insert(extra.clone());
        }

        let mut prepared_adds = Vec::with_capacity(input.add_references.len());
        for r in input.add_references {
            let rp = r.project_uid.trim().to_owned();
            let rt = r.resource_type.trim().to_owned();
            let ru = r.resource_uid.trim().to_owned();
            if rp.is_empty() || rt.is_empty() || ru.is_empty() {
                return Err(AiSessionError::InvalidInput(
                    "reference project_uid, resource_type, and resource_uid are required"
                        .to_owned(),
                ));
            }
            if !allowed_projects.contains(&rp) {
                return Err(AiSessionError::CrossProjectForbidden(format!(
                    "reference project '{rp}' is not in session scope"
                )));
            }
            let src_ver = match r
                .source_version
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(v) => v.to_owned(),
                None => self
                    .resolve_live_version(&rp, &rt, &ru)
                    .await?
                    .unwrap_or_else(|| "1".to_owned()),
            };
            let sel_json = serde_json::to_string(&r.selection_json.unwrap_or_else(|| json!({})))
                .unwrap_or_else(|_| "{}".to_owned());
            let ref_uid = gen_uid("ref")?;
            prepared_adds.push((ref_uid, rp, rt, ru, src_ver, sel_json));
        }

        let next_title = input
            .title
            .map(|t| t.trim().to_owned())
            .unwrap_or(row.title);
        let next_draft = input.draft_text.unwrap_or(row.draft_text);
        let next_model = match input.model_uid {
            Some(raw) => {
                let trimmed = raw.trim().to_owned();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }
            None => row.model_uid,
        };
        let extra_json = serde_json::to_string(&next_extra).unwrap_or_else(|_| "[]".to_owned());
        let remove_uids: Vec<String> = input
            .remove_ref_uids
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let now = now_ms();
        let suid_db = row.session_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_sessions
                     SET title = ?1,
                         draft_text = ?2,
                         model_uid = ?3,
                         extra_project_uids_json = ?4,
                         updated_at_ms = ?5
                     WHERE session_uid = ?6",
                    params![
                        next_title,
                        next_draft,
                        next_model,
                        extra_json,
                        now,
                        suid_db
                    ],
                )?;
                for rem_uid in remove_uids {
                    tx.execute(
                        "UPDATE ai_session_references
                         SET included = 0
                         WHERE session_uid = ?1 AND ref_uid = ?2",
                        params![suid_db, rem_uid],
                    )?;
                }
                for (ref_uid, rp, rt, ru, src_ver, sel_json) in prepared_adds {
                    tx.execute(
                        "INSERT INTO ai_session_references (
                            ref_uid, session_uid, project_uid, resource_type, resource_uid,
                            source_version, selection_json, included, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
                        params![ref_uid, suid_db, rp, rt, ru, src_ver, sel_json, now],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;

        let updated = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;
        self.build_session_detail(updated).await
    }

    /// Delete a private AI session (owner-only).
    pub async fn delete_session(
        &self,
        actor_uid: &str,
        request_id: &str,
        session_uid: &str,
    ) -> Result<(), AiSessionError> {
        let row = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;
        let suid = row.session_uid;
        self.pool
            .write(move |conn| {
                conn.execute("DELETE FROM ai_sessions WHERE session_uid = ?1", [&suid])?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    async fn resolve_session_model(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        session: &SessionRow,
    ) -> Result<AiModelRecord, AiSessionError> {
        if let Some(ref muid) = session.model_uid
            && !muid.trim().is_empty()
        {
            let model = self.ai_models.get_model(muid.trim()).await?;
            if !model.enabled {
                return Err(AiSessionError::Forbidden(
                    "selected session model is disabled".to_owned(),
                ));
            }
            if !is_root_admin
                && model.allowed_member_mode == "restricted"
                && !model.allowed_member_uids.iter().any(|u| u == actor_uid)
            {
                return Err(AiSessionError::Forbidden(
                    "actor is not authorized to use selected session model".to_owned(),
                ));
            }
            return Ok(model);
        }

        let puid = session.project_uid.clone();
        let project_default_uid: Option<String> = self
            .pool
            .read(move |conn| {
                let val: Option<Option<String>> = conn
                    .query_row(
                        "SELECT default_model_uid FROM project_ai_configs WHERE project_uid = ?1",
                        [&puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(val.flatten())
            })
            .await?;

        if let Some(ref muid) = project_default_uid
            && !muid.trim().is_empty()
            && let Ok(model) = self.ai_models.get_model(muid.trim()).await
        {
            let actor_eligible = is_root_admin
                || model.allowed_member_mode != "restricted"
                || model.allowed_member_uids.iter().any(|u| u == actor_uid);
            if model.enabled && actor_eligible {
                return Ok(model);
            }
        }

        let resolved = self
            .ai_models
            .resolve_routing(
                actor_uid,
                is_root_admin,
                &session.purpose,
                Some(&session.project_uid),
            )
            .await?;
        Ok(self.ai_models.get_model(&resolved.model_uid).await?)
    }

    /// Compute pre-call disclosure before any model call (owner-only).
    pub async fn compute_disclosure(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        session_uid: &str,
    ) -> Result<PreCallDisclosure, AiSessionError> {
        let session = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;
        let model = self
            .resolve_session_model(actor_uid, is_root_admin, &session)
            .await?;
        let included_refs = self
            .load_session_references(&session.session_uid, true)
            .await?;
        Ok(build_disclosure(&session, &model, &included_refs))
    }

    async fn load_live_reference_resources(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        included_refs: &[AiSessionReferenceRecord],
    ) -> Result<(Vec<SelectedResourceInput>, Vec<String>), AiSessionError> {
        let mut selected = Vec::new();
        let mut notes = Vec::new();

        for r in included_refs {
            let has_membership = self
                .check_project_membership(actor_uid, is_root_admin, &r.project_uid)
                .await?;
            if !has_membership {
                notes.push(format!(
                    "reference {} ({}:{}) skipped: project access revoked",
                    r.ref_uid, r.resource_type, r.resource_uid
                ));
                continue;
            }

            let rtype = r.resource_type.trim().to_ascii_lowercase();
            let puid = r.project_uid.clone();
            let ruid = r.resource_uid.clone();
            let sel = r.selection_json.clone();

            match rtype.as_str() {
                "doc" | "document" | "doc_document" => {
                    let row = self
                        .pool
                        .read(move |conn| {
                            let rec = conn
                                .query_row(
                                    "SELECT d.title, d.plain_text, d.current_version
                                     FROM doc_documents d
                                     JOIN projects p ON p.id = d.project_id
                                     WHERE d.doc_uid = ?1 AND p.project_uid = ?2
                                       AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    params![ruid, puid],
                                    |row| {
                                        Ok((
                                            row.get::<_, String>(0)?,
                                            row.get::<_, String>(1)?,
                                            row.get::<_, i64>(2)?,
                                        ))
                                    },
                                )
                                .optional()?;
                            Ok(rec)
                        })
                        .await?;
                    if let Some((title, plain_text, ver)) = row {
                        let (narrowed, was_truncated) =
                            truncate_chars(&plain_text, MAX_NARROWED_TEXT_CHARS);
                        if was_truncated {
                            notes.push(format!(
                                "reference {} (doc:{}) narrowed to {} chars",
                                r.ref_uid, r.resource_uid, MAX_NARROWED_TEXT_CHARS
                            ));
                        }
                        let mut fields = HashMap::new();
                        fields.insert("title".to_owned(), Value::String(title));
                        fields.insert("plain_text".to_owned(), Value::String(narrowed));
                        fields.insert("version".to_owned(), Value::String(ver.to_string()));
                        selected.push(SelectedResourceInput {
                            project_uid: r.project_uid.clone(),
                            resource_type: "doc".to_owned(),
                            resource_uid: r.resource_uid.clone(),
                            fields,
                        });
                    } else {
                        notes.push(format!(
                            "reference {} (doc:{}) missing or deleted",
                            r.ref_uid, r.resource_uid
                        ));
                    }
                }
                "task" => {
                    let row = self
                        .pool
                        .read(move |conn| {
                            let rec = conn
                                .query_row(
                                    "SELECT t.title, t.description, t.status, t.priority,
                                            t.blocked_reason, t.blocked_next_step, t.due_date, t.version
                                     FROM tasks t
                                     JOIN projects p ON p.id = t.project_id
                                     WHERE t.task_uid = ?1 AND p.project_uid = ?2
                                       AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    params![ruid, puid],
                                    |row| {
                                        Ok((
                                            row.get::<_, String>(0)?,
                                            row.get::<_, String>(1)?,
                                            row.get::<_, String>(2)?,
                                            row.get::<_, String>(3)?,
                                            row.get::<_, String>(4)?,
                                            row.get::<_, String>(5)?,
                                            row.get::<_, Option<String>>(6)?,
                                            row.get::<_, i64>(7)?,
                                        ))
                                    },
                                )
                                .optional()?;
                            Ok(rec)
                        })
                        .await?;
                    if let Some((
                        title,
                        description,
                        status,
                        priority,
                        blocked_reason,
                        blocked_next_step,
                        due_date,
                        ver,
                    )) = row
                    {
                        let (narrowed_desc, was_truncated) =
                            truncate_chars(&description, MAX_NARROWED_TEXT_CHARS);
                        if was_truncated {
                            notes.push(format!(
                                "reference {} (task:{}) description narrowed to {} chars",
                                r.ref_uid, r.resource_uid, MAX_NARROWED_TEXT_CHARS
                            ));
                        }
                        let mut fields = HashMap::new();
                        fields.insert("title".to_owned(), Value::String(title));
                        fields.insert("description".to_owned(), Value::String(narrowed_desc));
                        fields.insert("status".to_owned(), Value::String(status));
                        fields.insert("priority".to_owned(), Value::String(priority));
                        if !blocked_reason.is_empty() {
                            fields.insert(
                                "blocked_reason".to_owned(),
                                Value::String(blocked_reason),
                            );
                        }
                        if !blocked_next_step.is_empty() {
                            fields.insert(
                                "blocked_next_step".to_owned(),
                                Value::String(blocked_next_step),
                            );
                        }
                        if let Some(dd) = due_date {
                            fields.insert("due_date".to_owned(), Value::String(dd));
                        }
                        fields.insert("version".to_owned(), Value::String(ver.to_string()));
                        // Merge any structured extra fields present in selection_json if provided as an object
                        if let Some(extra_obj) = sel.get("fields").and_then(Value::as_object) {
                            for (k, v) in extra_obj {
                                fields.entry(k.clone()).or_insert_with(|| v.clone());
                            }
                        }
                        selected.push(SelectedResourceInput {
                            project_uid: r.project_uid.clone(),
                            resource_type: "task".to_owned(),
                            resource_uid: r.resource_uid.clone(),
                            fields,
                        });
                    } else {
                        notes.push(format!(
                            "reference {} (task:{}) missing or deleted",
                            r.ref_uid, r.resource_uid
                        ));
                    }
                }
                "table_record" | "record" | "tbl_record" => {
                    let row = self
                        .pool
                        .read(move |conn| {
                            let rec = conn
                                .query_row(
                                    "SELECT r.values_json, r.version, t.id
                                     FROM tbl_records r
                                     JOIN tbl_tables t ON t.id = r.table_id
                                     JOIN projects p ON p.id = t.project_id
                                     WHERE r.record_uid = ?1 AND p.project_uid = ?2
                                       AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL
                                       AND p.deleted_at_ms IS NULL",
                                    params![ruid, puid],
                                    |row| {
                                        Ok((
                                            row.get::<_, String>(0)?,
                                            row.get::<_, i64>(1)?,
                                            row.get::<_, i64>(2)?,
                                        ))
                                    },
                                )
                                .optional()?;
                            let Some((values_json, ver, table_id)) = rec else {
                                return Ok(None);
                            };
                            let mut field_names = HashMap::new();
                            let mut stmt = conn.prepare(
                                "SELECT field_uid, name FROM tbl_fields
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                            )?;
                            let mapped = stmt.query_map([table_id], |fr| {
                                Ok((fr.get::<_, String>(0)?, fr.get::<_, String>(1)?))
                            })?;
                            for item in mapped {
                                let (fuid, fname) = item?;
                                field_names.insert(fuid, fname);
                            }
                            Ok(Some((values_json, ver, field_names)))
                        })
                        .await?;
                    if let Some((values_json, ver, field_names)) = row {
                        let mut fields = HashMap::new();
                        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&values_json)
                        {
                            for (k, v) in obj {
                                let display_key =
                                    field_names.get(&k).cloned().unwrap_or(k);
                                let bounded_val = match v {
                                    Value::String(s) => {
                                        Value::String(truncate_chars(&s, MAX_NARROWED_TEXT_CHARS).0)
                                    }
                                    other => other,
                                };
                                fields.insert(display_key, bounded_val);
                            }
                        }
                        fields.insert("version".to_owned(), Value::String(ver.to_string()));
                        selected.push(SelectedResourceInput {
                            project_uid: r.project_uid.clone(),
                            resource_type: "table_record".to_owned(),
                            resource_uid: r.resource_uid.clone(),
                            fields,
                        });
                    } else {
                        notes.push(format!(
                            "reference {} (table_record:{}) missing or deleted",
                            r.ref_uid, r.resource_uid
                        ));
                    }
                }
                "table" | "tbl_table" => {
                    let data = self
                        .pool
                        .read(move |conn| {
                            let table_id: Option<i64> = conn
                                .query_row(
                                    "SELECT t.id
                                     FROM tbl_tables t
                                     JOIN projects p ON p.id = t.project_id
                                     WHERE t.table_uid = ?1 AND p.project_uid = ?2
                                       AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    params![ruid, puid],
                                    |row| row.get(0),
                                )
                                .optional()?;
                            let Some(tid) = table_id else {
                                return Ok(None);
                            };
                            let mut field_names = HashMap::new();
                            let mut fstmt = conn.prepare(
                                "SELECT field_uid, name FROM tbl_fields
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                            )?;
                            let fmapped = fstmt.query_map([tid], |fr| {
                                Ok((fr.get::<_, String>(0)?, fr.get::<_, String>(1)?))
                            })?;
                            for item in fmapped {
                                let (fuid, fname) = item?;
                                field_names.insert(fuid, fname);
                            }
                            let total_rows: i64 = conn.query_row(
                                "SELECT COUNT(*) FROM tbl_records
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                                [tid],
                                |row| row.get(0),
                            )?;
                            let mut rstmt = conn.prepare(
                                "SELECT record_uid, values_json FROM tbl_records
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                 ORDER BY position ASC, id ASC
                                 LIMIT ?2",
                            )?;
                            let rmapped = rstmt.query_map(
                                params![tid, MAX_NARROWED_TABLE_ROWS as i64],
                                |rr| Ok((rr.get::<_, String>(0)?, rr.get::<_, String>(1)?)),
                            )?;
                            let mut rows = Vec::new();
                            for item in rmapped {
                                rows.push(item?);
                            }
                            Ok(Some((total_rows, field_names, rows)))
                        })
                        .await?;
                    if let Some((total_rows, field_names, rows)) = data {
                        if total_rows as usize > MAX_NARROWED_TABLE_ROWS {
                            notes.push(format!(
                                "reference {} (table:{}) narrowed to {} of {} rows",
                                r.ref_uid, r.resource_uid, MAX_NARROWED_TABLE_ROWS, total_rows
                            ));
                        }
                        for (rec_uid, values_json) in rows {
                            let mut fields = HashMap::new();
                            if let Ok(Value::Object(obj)) =
                                serde_json::from_str::<Value>(&values_json)
                            {
                                for (k, v) in obj {
                                    let display_key =
                                        field_names.get(&k).cloned().unwrap_or(k);
                                    fields.insert(display_key, v);
                                }
                            }
                            selected.push(SelectedResourceInput {
                                project_uid: r.project_uid.clone(),
                                resource_type: "table_record".to_owned(),
                                resource_uid: rec_uid,
                                fields,
                            });
                        }
                    } else {
                        notes.push(format!(
                            "reference {} (table:{}) missing or deleted",
                            r.ref_uid, r.resource_uid
                        ));
                    }
                }
                "file" => {
                    let row = self
                        .pool
                        .read(move |conn| {
                            let rec = conn
                                .query_row(
                                    "SELECT f.name, f.current_version
                                     FROM files f
                                     JOIN projects p ON p.id = f.project_id
                                     WHERE f.file_uid = ?1 AND p.project_uid = ?2
                                       AND f.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    params![ruid, puid],
                                    |row| {
                                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                                    },
                                )
                                .optional()?;
                            Ok(rec)
                        })
                        .await?;
                    if let Some((name, ver)) = row {
                        let mut fields = HashMap::new();
                        fields.insert("name".to_owned(), Value::String(name));
                        fields.insert("version".to_owned(), Value::String(ver.to_string()));
                        selected.push(SelectedResourceInput {
                            project_uid: r.project_uid.clone(),
                            resource_type: "file".to_owned(),
                            resource_uid: r.resource_uid.clone(),
                            fields,
                        });
                    } else {
                        notes.push(format!(
                            "reference {} (file:{}) missing or deleted",
                            r.ref_uid, r.resource_uid
                        ));
                    }
                }
                "workbook" | "wb_workbook" => {
                    let row = self
                        .pool
                        .read(move |conn| {
                            let rec = conn
                                .query_row(
                                    "SELECT w.id, w.name, w.current_version
                                     FROM wb_workbooks w
                                     JOIN projects p ON p.id = w.project_id
                                     WHERE w.workbook_uid = ?1 AND p.project_uid = ?2
                                       AND w.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    params![ruid, puid],
                                    |row| {
                                        Ok((
                                            row.get::<_, i64>(0)?,
                                            row.get::<_, String>(1)?,
                                            row.get::<_, i64>(2)?,
                                        ))
                                    },
                                )
                                .optional()?;
                            let Some((wb_id, name, ver)) = rec else {
                                return Ok(None);
                            };
                            let mut stmt = conn.prepare(
                                "SELECT name FROM wb_sheets
                                 WHERE workbook_id = ?1
                                 ORDER BY position ASC, id ASC",
                            )?;
                            let sheet_names: Vec<String> = stmt
                                .query_map([wb_id], |sr| sr.get::<_, String>(0))?
                                .collect::<Result<Vec<_>, _>>()?;
                            Ok(Some((name, ver, sheet_names)))
                        })
                        .await?;
                    if let Some((name, ver, sheet_names)) = row {
                        let mut fields = HashMap::new();
                        fields.insert("name".to_owned(), Value::String(name));
                        fields.insert("version".to_owned(), Value::String(ver.to_string()));
                        fields.insert(
                            "sheets".to_owned(),
                            Value::Array(sheet_names.into_iter().map(Value::String).collect()),
                        );
                        selected.push(SelectedResourceInput {
                            project_uid: r.project_uid.clone(),
                            resource_type: "workbook".to_owned(),
                            resource_uid: r.resource_uid.clone(),
                            fields,
                        });
                    } else {
                        notes.push(format!(
                            "reference {} (workbook:{}) missing or deleted",
                            r.ref_uid, r.resource_uid
                        ));
                    }
                }
                _ => {
                    notes.push(format!(
                        "reference {} ({}:{}) unsupported resource_type",
                        r.ref_uid, r.resource_type, r.resource_uid
                    ));
                }
            }
        }

        Ok((selected, notes))
    }

    async fn build_sanitized_system_prompt(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        session: &SessionRow,
        disclosure: &PreCallDisclosure,
        included_refs: &[AiSessionReferenceRecord],
    ) -> Result<(String, Vec<String>), AiSessionError> {
        let (selected_resources, mut notes) = self
            .load_live_reference_resources(actor_uid, is_root_admin, included_refs)
            .await?;

        // Filter extra_project_uids to only those where actor still has live membership
        let mut live_extra_projects = Vec::new();
        for extra in &session.extra_project_uids {
            if self
                .check_project_membership(actor_uid, is_root_admin, extra)
                .await?
            {
                live_extra_projects.push(extra.clone());
            } else {
                notes.push(format!(
                    "extra project {extra} skipped: project access revoked"
                ));
            }
        }

        let resolved_ctx = self
            .ai_context
            .resolve_context(
                actor_uid,
                is_root_admin,
                request_id,
                &session.project_uid,
                ResolveAiContextInput {
                    extra_project_uids: live_extra_projects,
                    selected_resources,
                    target_host: Some(disclosure.recipient_host.clone()),
                    previous_project_uid: None,
                },
            )
            .await?;

        let mut system_sections = vec![resolved_ctx.assembled_prompt_input];

        // Append bounded recent conversation history from this private session only.
        let prior_messages = self.load_session_messages(&session.session_uid).await?;
        let recent: Vec<&AiSessionMessageRecord> = prior_messages
            .iter()
            .filter(|m| m.status == "completed" && !m.content.trim().is_empty())
            .rev()
            .take(MAX_HISTORY_TURNS_IN_SYSTEM)
            .collect();
        if !recent.is_empty() {
            let mut lines = vec!["[SESSION_HISTORY]".to_owned()];
            for msg in recent.into_iter().rev() {
                let (snippet, _) = truncate_chars(&msg.content, MAX_HISTORY_MSG_CHARS);
                lines.push(format!("{}: {}", msg.role, snippet));
            }
            lines.push("[/SESSION_HISTORY]".to_owned());
            system_sections.push(lines.join("\n"));
        }

        Ok((system_sections.join("\n\n"), notes))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_tracked_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_locale: Option<&str>,
        actor_locale: Option<&str>,
        session_uid: &str,
        stream_input: StreamRunInput,
    ) -> Result<(AiModelRunRecord, String), AiSessionError> {
        let prepared = self
            .ai_runtime
            .prepare_stream_run(
                actor_uid,
                is_root_admin,
                request_id,
                request_locale,
                actor_locale,
                stream_input,
            )
            .await?;

        match prepared {
            PreparedStreamRun::IdempotentReplay(res) => Ok((res.run, res.output)),
            PreparedStreamRun::Ready(ready) => {
                let run_uid = ready.run_uid.clone();
                if let Ok(mut guard) = self.active_session_runs.lock() {
                    guard.insert(session_uid.to_owned(), run_uid.clone());
                }
                let _guard = ActiveRunGuard {
                    map: self.active_session_runs.clone(),
                    session_uid: session_uid.to_owned(),
                    run_uid,
                };
                let res = self.ai_runtime.execute_stream_run(*ready, None).await?;
                Ok((res.run, res.output))
            }
        }
    }

    /// Send a prompt message in a private AI session:
    /// 1. Owner-only check
    /// 2. Persist `draft_text = prompt` first (preserved if model unavailable/fails)
    /// 3. Load ONLY `included = 1` references + live membership check + narrowing + `ai_context.resolve_context`
    /// 4. Call `ai_runtime` with sanitized context
    /// 5. Persist user + assistant messages (with `disclosure_snapshot_json`), clear draft only on `completed`.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_message(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_locale: Option<&str>,
        actor_locale: Option<&str>,
        session_uid: &str,
        input: SendMessageInput,
    ) -> Result<SendMessageResult, AiSessionError> {
        let session = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;

        let prompt = input.prompt;
        if prompt.trim().is_empty() {
            return Err(AiSessionError::InvalidInput(
                "prompt is required".to_owned(),
            ));
        }

        // Step 2: Save draft_text immediately so it survives model unavailability/failures.
        let now_draft = now_ms();
        let suid_draft = session.session_uid.clone();
        let prompt_draft = prompt.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE ai_sessions SET draft_text = ?1, updated_at_ms = ?2 WHERE session_uid = ?3",
                    params![prompt_draft, now_draft, suid_draft],
                )?;
                Ok(())
            })
            .await?;

        // Step 3: Resolve model, load ONLY included = 1 references, build disclosure & sanitized context.
        let model = self
            .resolve_session_model(actor_uid, is_root_admin, &session)
            .await?;
        let included_refs = self
            .load_session_references(&session.session_uid, true)
            .await?;
        let disclosure = build_disclosure(&session, &model, &included_refs);

        let (system_prompt, partial_or_missing_notes) = self
            .build_sanitized_system_prompt(
                actor_uid,
                is_root_admin,
                request_id,
                &session,
                &disclosure,
                &included_refs,
            )
            .await?;

        // Step 4: Execute model run via AiRuntimeService.
        let (run, output_text) = self
            .execute_tracked_run(
                actor_uid,
                is_root_admin,
                request_id,
                request_locale,
                actor_locale,
                &session.session_uid,
                StreamRunInput {
                    purpose: session.purpose.clone(),
                    project_uid: Some(session.project_uid.clone()),
                    model_uid: Some(model.model_uid.clone()),
                    prompt: prompt.clone(),
                    system_prompt: Some(system_prompt),
                    require_tools: false,
                    output_locale: input.output_locale,
                    idempotency_key: input.idempotency_key,
                    timeout_ms_override: None,
                },
            )
            .await?;

        // Step 5: Persist user + assistant messages, clear draft_text ONLY on completed.
        let user_msg_uid = gen_uid("msg")?;
        let asst_msg_uid = gen_uid("msg")?;
        let disclosure_val = serde_json::to_value(&disclosure).unwrap_or_else(|_| json!({}));
        let disclosure_json =
            serde_json::to_string(&disclosure_val).unwrap_or_else(|_| "{}".to_owned());
        let now_done = now_ms();
        let clear_draft = run.status == "completed";

        let user_message = AiSessionMessageRecord {
            message_uid: user_msg_uid.clone(),
            session_uid: session.session_uid.clone(),
            role: "user".to_owned(),
            content: prompt.clone(),
            status: "completed".to_owned(),
            error_code: String::new(),
            model_uid: Some(run.model_uid.clone()),
            input_tokens: 0,
            output_tokens: 0,
            request_locale: run.output_locale.clone(),
            disclosure_snapshot: disclosure_val.clone(),
            created_at_ms: now_done,
        };

        let assistant_message = AiSessionMessageRecord {
            message_uid: asst_msg_uid.clone(),
            session_uid: session.session_uid.clone(),
            role: "assistant".to_owned(),
            content: output_text.clone(),
            status: run.status.clone(),
            error_code: run.error_code.clone(),
            model_uid: Some(run.model_uid.clone()),
            input_tokens: run.input_tokens,
            output_tokens: run.output_tokens,
            request_locale: run.output_locale.clone(),
            disclosure_snapshot: disclosure_val,
            created_at_ms: now_done,
        };

        let suid_db = session.session_uid.clone();
        let muid_db = run.model_uid.clone();
        let loc_db = run.output_locale.clone();
        let asst_status_db = run.status.clone();
        let asst_err_db = run.error_code.clone();
        let in_tok = run.input_tokens;
        let out_tok = run.output_tokens;
        let disc_db = disclosure_json;

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_messages (
                        message_uid, session_uid, role, content, status, error_code,
                        model_uid, input_tokens, output_tokens, request_locale,
                        disclosure_snapshot_json, created_at_ms
                     ) VALUES (?1, ?2, 'user', ?3, 'completed', '', ?4, 0, 0, ?5, ?6, ?7)",
                    params![
                        user_msg_uid,
                        suid_db,
                        prompt,
                        muid_db,
                        loc_db,
                        disc_db,
                        now_done
                    ],
                )?;
                tx.execute(
                    "INSERT INTO ai_messages (
                        message_uid, session_uid, role, content, status, error_code,
                        model_uid, input_tokens, output_tokens, request_locale,
                        disclosure_snapshot_json, created_at_ms
                     ) VALUES (?1, ?2, 'assistant', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        asst_msg_uid,
                        suid_db,
                        output_text,
                        asst_status_db,
                        asst_err_db,
                        muid_db,
                        in_tok,
                        out_tok,
                        loc_db,
                        disc_db,
                        now_done
                    ],
                )?;
                if clear_draft {
                    tx.execute(
                        "UPDATE ai_sessions SET draft_text = '', updated_at_ms = ?1 WHERE session_uid = ?2",
                        params![now_done, suid_db],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE ai_sessions SET updated_at_ms = ?1 WHERE session_uid = ?2",
                        params![now_done, suid_db],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(SendMessageResult {
            user_message,
            assistant_message,
            run,
            disclosure,
            partial_or_missing_notes,
        })
    }

    /// Stop an active run in this private AI session (owner-only).
    pub async fn stop_session(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        session_uid: &str,
    ) -> Result<bool, AiSessionError> {
        let session = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;
        let active_run_uid = self
            .active_session_runs
            .lock()
            .ok()
            .and_then(|map| map.get(&session.session_uid).cloned());
        if let Some(run_uid) = active_run_uid {
            let _ = self
                .ai_runtime
                .stop_run(actor_uid, is_root_admin, &run_uid)
                .await;
        }
        Ok(true)
    }

    /// Continue the latest assistant turn in this private AI session (owner-only).
    #[allow(clippy::too_many_arguments)]
    pub async fn continue_session(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_locale: Option<&str>,
        actor_locale: Option<&str>,
        session_uid: &str,
        input: ContinueSessionInput,
    ) -> Result<ContinueSessionResult, AiSessionError> {
        let session = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;

        let messages = self.load_session_messages(&session.session_uid).await?;
        let continue_prompt = if let Some(last_asst) =
            messages.iter().rev().find(|m| m.role == "assistant")
        {
            let trimmed = last_asst.content.trim();
            if trimmed.is_empty() {
                "Please continue the previous response.".to_owned()
            } else {
                let (tail, _) = truncate_chars(trimmed, 400);
                format!("Continue from the previous response:\n{tail}")
            }
        } else if !session.draft_text.trim().is_empty() {
            session.draft_text.clone()
        } else {
            "Please continue.".to_owned()
        };

        let model = self
            .resolve_session_model(actor_uid, is_root_admin, &session)
            .await?;
        let included_refs = self
            .load_session_references(&session.session_uid, true)
            .await?;
        let disclosure = build_disclosure(&session, &model, &included_refs);

        let (system_prompt, _notes) = self
            .build_sanitized_system_prompt(
                actor_uid,
                is_root_admin,
                request_id,
                &session,
                &disclosure,
                &included_refs,
            )
            .await?;

        let (run, output_text) = self
            .execute_tracked_run(
                actor_uid,
                is_root_admin,
                request_id,
                request_locale,
                actor_locale,
                &session.session_uid,
                StreamRunInput {
                    purpose: session.purpose.clone(),
                    project_uid: Some(session.project_uid.clone()),
                    model_uid: Some(model.model_uid.clone()),
                    prompt: continue_prompt,
                    system_prompt: Some(system_prompt),
                    require_tools: false,
                    output_locale: input.output_locale,
                    idempotency_key: None,
                    timeout_ms_override: None,
                },
            )
            .await?;

        let asst_msg_uid = gen_uid("msg")?;
        let disclosure_val = serde_json::to_value(&disclosure).unwrap_or_else(|_| json!({}));
        let disclosure_json =
            serde_json::to_string(&disclosure_val).unwrap_or_else(|_| "{}".to_owned());
        let now_done = now_ms();

        let assistant_message = AiSessionMessageRecord {
            message_uid: asst_msg_uid.clone(),
            session_uid: session.session_uid.clone(),
            role: "assistant".to_owned(),
            content: output_text.clone(),
            status: run.status.clone(),
            error_code: run.error_code.clone(),
            model_uid: Some(run.model_uid.clone()),
            input_tokens: run.input_tokens,
            output_tokens: run.output_tokens,
            request_locale: run.output_locale.clone(),
            disclosure_snapshot: disclosure_val,
            created_at_ms: now_done,
        };

        let suid_db = session.session_uid.clone();
        let muid_db = run.model_uid.clone();
        let loc_db = run.output_locale.clone();
        let asst_status_db = run.status.clone();
        let asst_err_db = run.error_code.clone();
        let in_tok = run.input_tokens;
        let out_tok = run.output_tokens;

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_messages (
                        message_uid, session_uid, role, content, status, error_code,
                        model_uid, input_tokens, output_tokens, request_locale,
                        disclosure_snapshot_json, created_at_ms
                     ) VALUES (?1, ?2, 'assistant', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        asst_msg_uid,
                        suid_db,
                        output_text,
                        asst_status_db,
                        asst_err_db,
                        muid_db,
                        in_tok,
                        out_tok,
                        loc_db,
                        disclosure_json,
                        now_done
                    ],
                )?;
                tx.execute(
                    "UPDATE ai_sessions SET updated_at_ms = ?1 WHERE session_uid = ?2",
                    params![now_done, suid_db],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ContinueSessionResult {
            assistant_message,
            run,
        })
    }

    /// Re-fetch the live source of an attached reference (owner-only + LIVE project membership check).
    /// If the user's project membership was revoked after session creation, MUST return `Forbidden` (403).
    pub async fn get_reference_source(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        session_uid: &str,
        ref_uid: &str,
    ) -> Result<ReferenceSourceView, AiSessionError> {
        let session = self
            .load_session_row_owner_only(actor_uid, request_id, session_uid)
            .await?;
        let suid = session.session_uid.clone();
        let ruid_param = ref_uid.trim().to_owned();

        let ref_row = self
            .pool
            .read(move |conn| {
                let rec = conn
                    .query_row(
                        "SELECT ref_uid, session_uid, project_uid, resource_type, resource_uid,
                                source_version, selection_json, included, created_at_ms
                         FROM ai_session_references
                         WHERE session_uid = ?1 AND ref_uid = ?2",
                        params![suid, ruid_param],
                        |r| {
                            let sel_json: String = r.get(6)?;
                            let inc: i64 = r.get(7)?;
                            Ok(AiSessionReferenceRecord {
                                ref_uid: r.get(0)?,
                                session_uid: r.get(1)?,
                                project_uid: r.get(2)?,
                                resource_type: r.get(3)?,
                                resource_uid: r.get(4)?,
                                source_version: r.get(5)?,
                                selection_json: serde_json::from_str(&sel_json)
                                    .unwrap_or_else(|_| json!({})),
                                included: inc != 0,
                                created_at_ms: r.get(8)?,
                            })
                        },
                    )
                    .optional()?;
                Ok(rec)
            })
            .await?;

        let Some(ref_rec) = ref_row else {
            return Err(AiSessionError::NotFound(format!(
                "reference not found: {ref_uid}"
            )));
        };

        // LIVE project membership revocation guard: MUST re-verify membership right now.
        if !self
            .check_project_membership(actor_uid, is_root_admin, &ref_rec.project_uid)
            .await?
        {
            self.audit_denied(
                actor_uid,
                request_id,
                "ai.session.reference_source",
                &format!(
                    "session_uid={} ref_uid={} project_uid={} reason=membership_revoked",
                    session.session_uid, ref_rec.ref_uid, ref_rec.project_uid
                ),
            )
            .await;
            return Err(AiSessionError::Forbidden(
                "project membership revoked; cannot access reference source".to_owned(),
            ));
        }

        let rtype = ref_rec.resource_type.trim().to_ascii_lowercase();
        let puid = ref_rec.project_uid.clone();
        let res_uid = ref_rec.resource_uid.clone();

        let fetched: Option<(String, String, Value)> = match rtype.as_str() {
            "doc" | "document" | "doc_document" => {
                self.pool
                    .read(move |conn| {
                        let rec = conn
                            .query_row(
                                "SELECT d.title, d.plain_text, d.current_version
                                 FROM doc_documents d
                                 JOIN projects p ON p.id = d.project_id
                                 WHERE d.doc_uid = ?1 AND p.project_uid = ?2
                                   AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                params![res_uid, puid],
                                |row| {
                                    let title: String = row.get(0)?;
                                    let plain_text: String = row.get(1)?;
                                    let ver: i64 = row.get(2)?;
                                    Ok((
                                        ver.to_string(),
                                        title.clone(),
                                        json!({ "title": title, "plain_text": plain_text }),
                                    ))
                                },
                            )
                            .optional()?;
                        Ok(rec)
                    })
                    .await?
            }
            "task" => {
                self.pool
                    .read(move |conn| {
                        let rec = conn
                            .query_row(
                                "SELECT t.title, t.description, t.status, t.priority, t.version
                                 FROM tasks t
                                 JOIN projects p ON p.id = t.project_id
                                 WHERE t.task_uid = ?1 AND p.project_uid = ?2
                                   AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                params![res_uid, puid],
                                |row| {
                                    let title: String = row.get(0)?;
                                    let description: String = row.get(1)?;
                                    let status: String = row.get(2)?;
                                    let priority: String = row.get(3)?;
                                    let ver: i64 = row.get(4)?;
                                    Ok((
                                        ver.to_string(),
                                        title.clone(),
                                        json!({
                                            "title": title,
                                            "description": description,
                                            "status": status,
                                            "priority": priority,
                                        }),
                                    ))
                                },
                            )
                            .optional()?;
                        Ok(rec)
                    })
                    .await?
            }
            "table_record" | "record" | "tbl_record" => {
                let actor_db = actor_uid.to_owned();
                self.pool
                    .read(move |conn| {
                        let rec: Option<(i64, i64, String, i64)> = conn
                            .query_row(
                                "SELECT r.table_id, p.id, r.values_json, r.version
                                 FROM tbl_records r
                                 JOIN tbl_tables t ON t.id = r.table_id
                                 JOIN projects p ON p.id = t.project_id
                                 WHERE r.record_uid = ?1 AND p.project_uid = ?2
                                   AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL
                                   AND p.deleted_at_ms IS NULL",
                                params![res_uid, puid],
                                |row| {
                                    Ok((
                                        row.get(0)?,
                                        row.get(1)?,
                                        row.get(2)?,
                                        row.get(3)?,
                                    ))
                                },
                            )
                            .optional()?;
                        let Some((table_id, project_id, values_json, ver)) = rec else {
                            return Ok(None);
                        };
                        let fields = load_fields_for_table(conn, table_id).map_err(|e| match e {
                            TableError::Db(d) => d,
                            TableError::Sql(s) => DbError::Sqlite(s),
                            other => DbError::InvalidConfig(other.to_string()),
                        })?;
                        let (eff_subject, is_agent) =
                            resolve_effective_membership_subject(conn, &actor_db)?;
                        let project_role: Option<String> = conn
                            .query_row(
                                "SELECT role FROM project_memberships
                                 WHERE project_id = ?1 AND subject_uid = ?2
                                 LIMIT 1",
                                params![project_id, &eff_subject],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let team_role: Option<String> = if is_root_admin && !is_agent {
                            Some("root_admin".to_owned())
                        } else if is_agent {
                            None
                        } else {
                            conn.query_row(
                                "SELECT tm.role
                                 FROM team_memberships tm
                                 JOIN users u ON u.id = tm.user_id
                                 WHERE u.user_uid = ?1
                                 LIMIT 1",
                                params![&actor_db],
                                |r| r.get(0),
                            )
                            .optional()?
                        };
                        let access_ctx = FieldAccessContext {
                            subject_uid: eff_subject,
                            subject_kind: if is_agent {
                                SubjectKind::Agent
                            } else {
                                SubjectKind::Human
                            },
                            project_role,
                            team_role,
                            channel: FieldAccessChannel::View,
                        };
                        let mut values_map = match serde_json::from_str::<Value>(&values_json) {
                            Ok(Value::Object(m)) => m,
                            _ => serde_json::Map::new(),
                        };
                        let _ = redact_record_for_channel(
                            &fields,
                            &mut values_map,
                            &access_ctx,
                            RedactionMode::Omit,
                        );
                        for f in &fields {
                            if !can_access_field(f, &access_ctx) {
                                values_map.remove(&f.name);
                            }
                        }
                        Ok(Some((
                            ver.to_string(),
                            "table_record".to_owned(),
                            Value::Object(values_map),
                        )))
                    })
                    .await?
            }
            "file" => {
                self.pool
                    .read(move |conn| {
                        let rec = conn
                            .query_row(
                                "SELECT f.name, f.current_version
                                 FROM files f
                                 JOIN projects p ON p.id = f.project_id
                                 WHERE f.file_uid = ?1 AND p.project_uid = ?2
                                   AND f.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                params![res_uid, puid],
                                |row| {
                                    let name: String = row.get(0)?;
                                    let ver: i64 = row.get(1)?;
                                    Ok((ver.to_string(), name.clone(), json!({ "name": name })))
                                },
                            )
                            .optional()?;
                        Ok(rec)
                    })
                    .await?
            }
            "workbook" | "wb_workbook" => {
                self.pool
                    .read(move |conn| {
                        let rec = conn
                            .query_row(
                                "SELECT w.id, w.name, w.current_version, w.date_system, w.active_sheet_uid
                                 FROM wb_workbooks w
                                 JOIN projects p ON p.id = w.project_id
                                 WHERE w.workbook_uid = ?1 AND p.project_uid = ?2
                                   AND w.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                params![res_uid, puid],
                                |row| {
                                    Ok((
                                        row.get::<_, i64>(0)?,
                                        row.get::<_, String>(1)?,
                                        row.get::<_, i64>(2)?,
                                        row.get::<_, String>(3)?,
                                        row.get::<_, String>(4)?,
                                    ))
                                },
                            )
                            .optional()?;
                        let Some((wb_id, name, ver, date_system, active_sheet_uid)) = rec else {
                            return Ok(None);
                        };
                        let mut stmt = conn.prepare(
                            "SELECT sheet_uid, name FROM wb_sheets
                             WHERE workbook_id = ?1
                             ORDER BY position ASC, id ASC",
                        )?;
                        let sheets: Vec<Value> = stmt
                            .query_map([wb_id], |sr| {
                                Ok(json!({
                                    "sheet_uid": sr.get::<_, String>(0)?,
                                    "name": sr.get::<_, String>(1)?,
                                }))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(Some((
                            ver.to_string(),
                            name.clone(),
                            json!({
                                "name": name,
                                "current_version": ver,
                                "date_system": date_system,
                                "active_sheet_uid": active_sheet_uid,
                                "sheets": sheets,
                            }),
                        )))
                    })
                    .await?
            }
            _ => None,
        };

        let Some((live_version, title, content)) = fetched else {
            return Err(AiSessionError::NotFound(format!(
                "referenced resource not found: {}:{}",
                ref_rec.resource_type, ref_rec.resource_uid
            )));
        };

        Ok(ReferenceSourceView {
            ref_uid: ref_rec.ref_uid,
            project_uid: ref_rec.project_uid,
            resource_type: ref_rec.resource_type,
            resource_uid: ref_rec.resource_uid,
            source_version: ref_rec.source_version,
            live_version,
            title,
            content,
        })
    }

    async fn audit_denied(&self, actor_uid: &str, request_id: &str, action: &str, detail: &str) {
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let act = action.to_owned();
        let safe_detail = redact_secrets(detail);
        let _ = self
            .pool
            .write(move |conn| {
                record_denied_audit(conn, &rid, &actor, &act, &safe_detail)?;
                Ok(())
            })
            .await;
    }
}

fn map_session_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiSessionSummary> {
    let extra_json: String = r.get(3)?;
    Ok(AiSessionSummary {
        session_uid: r.get(0)?,
        owner_uid: r.get(1)?,
        project_uid: r.get(2)?,
        extra_project_uids: serde_json::from_str(&extra_json).unwrap_or_default(),
        title: r.get(4)?,
        model_uid: r.get(5)?,
        purpose: r.get(6)?,
        visibility: r.get(7)?,
        draft_text: r.get(8)?,
        status: r.get(9)?,
        message_count: r.get(10)?,
        reference_count: r.get(11)?,
        created_at_ms: r.get(12)?,
        updated_at_ms: r.get(13)?,
    })
}

fn build_disclosure(
    session: &SessionRow,
    model: &AiModelRecord,
    included_refs: &[AiSessionReferenceRecord],
) -> PreCallDisclosure {
    let recipient_host = extract_host_from_url(&model.base_url);
    let items: Vec<DisclosureReferenceItem> = included_refs
        .iter()
        .map(|r| DisclosureReferenceItem {
            ref_uid: r.ref_uid.clone(),
            project_uid: r.project_uid.clone(),
            resource_type: r.resource_type.clone(),
            resource_uid: r.resource_uid.clone(),
            source_version: r.source_version.clone(),
            selection_json: r.selection_json.clone(),
        })
        .collect();
    let scope_summary = format!(
        "project={}, extra_projects={}, included_references={}",
        session.project_uid,
        session.extra_project_uids.len(),
        items.len()
    );
    PreCallDisclosure {
        recipient_host,
        purpose: session.purpose.clone(),
        project_uid: session.project_uid.clone(),
        extra_project_uids: session.extra_project_uids.clone(),
        model_uid: model.model_uid.clone(),
        model_name: model.name.clone(),
        adapter_kind: model.adapter_kind.clone(),
        scope_summary,
        included_references: items,
        stripped_fields_policy_active: true,
    }
}
