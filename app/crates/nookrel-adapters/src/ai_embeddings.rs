//! Authorized External Embeddings, SQLite Packed f32 Vector Storage, Model/Dimension
//! Isolation, Bounded-Memory Batched Hybrid Search & Immediate Revocation (T115).

use crate::ai_context::{
    AiContextError, AiContextService, ResolveAiContextInput, SelectedResourceInput,
};
use crate::ai_models::{
    AiModelError, AiModelService, build_pinned_http_client, is_cloud_metadata_host,
};
use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::validate_redirect_chain;
use crate::search_index::{SearchError, SearchIndexService, SearchQuery};
use nookrel_domain::blake3_hex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const DEFAULT_BATCH_SIZE: usize = 128;
pub const DEFAULT_MAX_CANDIDATE_BYTES: usize = 4 * 1024 * 1024;
const MIN_CANDIDATE_BYTES: usize = 256;
const MAX_CANDIDATE_BYTES_CAP: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum AiEmbeddingError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("outbound denied: {0}")]
    OutboundDenied(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("dimension mismatch: expected {expected}, got {actual}")]
    DimensionMismatch { expected: usize, actual: usize },
    #[error("provider error: {0}")]
    Provider(String),
    #[error("model error: {0}")]
    Model(#[from] AiModelError),
    #[error("context error: {0}")]
    Context(#[from] AiContextError),
    #[error("search error: {0}")]
    Search(#[from] SearchError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingIndexState {
    pub enabled: bool,
    pub active_model_uid: String,
    pub active_dimensions: i64,
    pub index_version: i64,
    pub chunk_count: i64,
    pub updated_by_uid: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateEmbeddingConfigInput {
    pub enabled: bool,
    #[serde(default)]
    pub model_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingChunkInput {
    pub text: String,
    #[serde(default = "default_location")]
    pub location: Value,
}

fn default_location() -> Value {
    json!({})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexEmbeddingInput {
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub source_version: i64,
    #[serde(default)]
    pub chunks: Vec<EmbeddingChunkInput>,
    #[serde(default)]
    pub fields: Option<HashMap<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexEmbeddingResult {
    pub indexed: usize,
    pub disabled: bool,
    pub model_uid: String,
    pub dimensions: usize,
    pub stripped_fields: Vec<String>,
    pub removed_stale_chunks: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RebuildEmbeddingsInput {
    #[serde(default)]
    pub project_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RebuildEmbeddingsResult {
    pub cleared_chunks: usize,
    pub index_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridSearchInput {
    pub query: String,
    #[serde(default)]
    pub project_uid: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub batch_size: Option<usize>,
    #[serde(default)]
    pub max_candidate_bytes: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridSearchHit {
    pub resource_type: String,
    pub resource_uid: String,
    pub project_uid: String,
    pub source_version: i64,
    pub title: String,
    pub snippet: String,
    pub location_json: Value,
    pub keyword_score: f64,
    pub semantic_score: f64,
    pub hybrid_score: f64,
    pub matched_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridSearchResponse {
    pub query: String,
    pub mode: String,
    pub embedding_enabled: bool,
    pub active_model_uid: String,
    pub active_dimensions: i64,
    pub index_version: i64,
    pub batches_scanned: usize,
    pub candidate_bytes_peak: usize,
    pub max_candidate_bytes: usize,
    pub total: usize,
    pub hits: Vec<HybridSearchHit>,
}

#[derive(Debug, Clone)]
struct SemanticCandidate {
    project_id: i64,
    project_uid: String,
    resource_type: String,
    resource_uid: String,
    source_version: i64,
    updated_at_ms: i64,
    snippet_text: String,
    location_json: String,
    score: f64,
}

struct PreparedChunkRow {
    chunk_uid: String,
    chunk_idx: i64,
    content_hash: String,
    snippet: String,
    loc_json: String,
    blob: Vec<u8>,
    norm: f64,
}

struct ChunkBatchRow {
    row_id: i64,
    project_id: i64,
    project_uid: String,
    resource_type: String,
    resource_uid: String,
    source_version: i64,
    updated_at_ms: i64,
    snippet_text: String,
    location_json: String,
    vector_blob: Vec<u8>,
    vector_norm: f64,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> Result<String, AiEmbeddingError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes)
        .map_err(|e| AiEmbeddingError::InvalidInput(format!("entropy unavailable: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

/// Pack a slice of `f32` into little-endian bytes for SQLite `BLOB` storage.
pub fn pack_f32_le(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Compute L2 norm of an `f32` vector.
pub fn l2_norm(vec: &[f32]) -> f64 {
    let mut sum = 0.0_f64;
    for &v in vec {
        let f = f64::from(v);
        sum += f * f;
    }
    sum.sqrt()
}

/// Compute cosine similarity between `query` (with precomputed `query_norm`) and a packed little-endian `f32` blob.
pub fn cosine_similarity_packed(
    query: &[f32],
    query_norm: f64,
    blob: &[u8],
    chunk_norm: f64,
) -> Option<f64> {
    if query.is_empty() || blob.len() != query.len() * 4 {
        return None;
    }
    if query_norm <= 0.0 || chunk_norm <= 0.0 || !query_norm.is_finite() || !chunk_norm.is_finite()
    {
        return Some(0.0);
    }
    let mut dot = 0.0_f64;
    let (chunks, _) = blob.as_chunks::<4>();
    for (q, &arr) in query.iter().zip(chunks.iter()) {
        let val = f32::from_le_bytes(arr);
        dot += f64::from(*q) * f64::from(val);
    }
    let cos = dot / (query_norm * chunk_norm);
    if cos.is_finite() {
        Some(cos)
    } else {
        Some(0.0)
    }
}

fn parse_url_parts(url: &str) -> Result<(String, String, u16), AiEmbeddingError> {
    if url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err(AiEmbeddingError::InvalidInput(
            "invalid characters in URL".to_owned(),
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| AiEmbeddingError::InvalidInput("URL missing scheme".to_owned()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(AiEmbeddingError::OutboundDenied(format!(
            "disallowed scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(AiEmbeddingError::InvalidInput(
            "empty authority or userinfo forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| AiEmbeddingError::InvalidInput("unclosed ipv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| AiEmbeddingError::InvalidInput("invalid port".to_owned()))?
        } else {
            return Err(AiEmbeddingError::InvalidInput(
                "unexpected trailing characters after ipv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| AiEmbeddingError::InvalidInput("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err(AiEmbeddingError::InvalidInput(
            "empty host or zero port".to_owned(),
        ));
    }
    Ok((scheme, host, port))
}

async fn resolve_host_ips(host: &str, port: u16) -> Result<Vec<IpAddr>, AiEmbeddingError> {
    if is_cloud_metadata_host(host) {
        return Err(AiEmbeddingError::OutboundDenied(format!(
            "cloud metadata host is unconditionally forbidden: {host}"
        )));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Ok(vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]);
    }
    let lookup = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    if let Ok(Ok(addrs)) = lookup {
        let mut ips = Vec::new();
        for addr in addrs {
            let ip = addr.ip();
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        if !ips.is_empty() {
            return Ok(ips);
        }
    }
    Err(AiEmbeddingError::OutboundDenied(format!(
        "failed to resolve host: {host}"
    )))
}

fn collect_string_values(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) => {
            let t = s.trim();
            if !t.is_empty() {
                out.push(t.to_owned());
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_string_values(item, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_string_values(v, out);
            }
        }
        _ => {}
    }
}

fn scrub_stripped_values(text: &str, forbidden_values: &[String]) -> String {
    let mut cleaned = redact_secrets(text);
    for secret in forbidden_values {
        if secret.len() >= 4 && cleaned.contains(secret.as_str()) {
            cleaned = cleaned.replace(secret.as_str(), "[REDACTED]");
        }
    }
    cleaned
}

fn scrub_api_key(raw: &str, api_key: &str) -> String {
    let mut cleaned = redact_secrets(raw);
    if !api_key.is_empty() && cleaned.contains(api_key) {
        cleaned = cleaned.replace(api_key, "[REDACTED]");
    }
    cleaned
}

#[derive(Clone)]
pub struct AiEmbeddingService {
    pool: Arc<DbPool>,
    ai_models: AiModelService,
    ai_context: AiContextService,
    search_index: SearchIndexService,
}

impl AiEmbeddingService {
    pub fn new(
        pool: Arc<DbPool>,
        ai_models: AiModelService,
        ai_context: AiContextService,
        search_index: SearchIndexService,
    ) -> Self {
        Self {
            pool,
            ai_models,
            ai_context,
            search_index,
        }
    }

    pub async fn get_config(&self) -> Result<EmbeddingIndexState, AiEmbeddingError> {
        let state = self
            .pool
            .read(|conn| {
                let (
                    enabled,
                    active_model_uid,
                    active_dimensions,
                    index_version,
                    updated_by_uid,
                    updated_at_ms,
                ): (i64, String, i64, i64, String, i64) = conn.query_row(
                    "SELECT enabled, active_model_uid, active_dimensions, index_version,
                            updated_by_uid, updated_at_ms
                     FROM embedding_index_state WHERE id = 1",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )?;
                let chunk_count: i64 =
                    conn.query_row("SELECT COUNT(1) FROM search_embedding_chunks", [], |r| {
                        r.get(0)
                    })?;
                Ok(EmbeddingIndexState {
                    enabled: enabled != 0,
                    active_model_uid,
                    active_dimensions,
                    index_version,
                    chunk_count,
                    updated_by_uid,
                    updated_at_ms,
                })
            })
            .await?;
        Ok(state)
    }

    /// Lightweight metadata-only state read avoiding `SELECT COUNT(1) FROM search_embedding_chunks`
    /// on latency-critical `hybrid_search` paths.
    async fn get_config_meta_only(&self) -> Result<EmbeddingIndexState, AiEmbeddingError> {
        let state = self
            .pool
            .read(|conn| {
                let (
                    enabled,
                    active_model_uid,
                    active_dimensions,
                    index_version,
                    updated_by_uid,
                    updated_at_ms,
                ): (i64, String, i64, i64, String, i64) = conn.query_row(
                    "SELECT enabled, active_model_uid, active_dimensions, index_version,
                            updated_by_uid, updated_at_ms
                     FROM embedding_index_state WHERE id = 1",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )?;
                Ok(EmbeddingIndexState {
                    enabled: enabled != 0,
                    active_model_uid,
                    active_dimensions,
                    index_version,
                    chunk_count: 0,
                    updated_by_uid,
                    updated_at_ms,
                })
            })
            .await?;
        Ok(state)
    }

    pub async fn update_config(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: UpdateEmbeddingConfigInput,
    ) -> Result<EmbeddingIndexState, AiEmbeddingError> {
        let current = self.get_config().await?;
        let requested_model = input
            .model_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let next_model_uid = match requested_model {
            Some(muid) => {
                let model = self.ai_models.get_model(&muid).await?;
                if !model.enabled {
                    return Err(AiEmbeddingError::InvalidInput(
                        "cannot select a disabled embedding model".to_owned(),
                    ));
                }
                muid
            }
            None => current.active_model_uid.clone(),
        };

        if input.enabled && next_model_uid.is_empty() {
            return Err(AiEmbeddingError::InvalidInput(
                "model_uid is required when enabling embeddings".to_owned(),
            ));
        }

        // When switching model_uid, reset active_dimensions = 0 so the first vector
        // returned by the new model sets the active dimension while isolating old-model chunks.
        let model_changed = next_model_uid != current.active_model_uid;
        let next_dimensions = if model_changed {
            0
        } else {
            current.active_dimensions
        };

        let now = now_ms();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let enabled_i64 = i64::from(input.enabled);
        let muid_db = next_model_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE embedding_index_state
                     SET enabled = ?1,
                         active_model_uid = ?2,
                         active_dimensions = ?3,
                         updated_by_uid = ?4,
                         updated_at_ms = ?5
                     WHERE id = 1",
                    params![enabled_i64, muid_db, next_dimensions, actor, now],
                )?;
                tx.execute(
                    "UPDATE search_index_meta SET embedding_enabled = ?1 WHERE id = 1",
                    params![enabled_i64],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.embeddings.config_updated', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "enabled={} active_model_uid={muid_db} active_dimensions={next_dimensions}",
                            enabled_i64 != 0
                        ),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        self.get_config().await
    }

    pub async fn index_resource(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        input: IndexEmbeddingInput,
    ) -> Result<IndexEmbeddingResult, AiEmbeddingError> {
        let state = self.get_config_meta_only().await?;
        if !state.enabled {
            return Ok(IndexEmbeddingResult {
                indexed: 0,
                disabled: true,
                model_uid: state.active_model_uid,
                dimensions: usize::try_from(state.active_dimensions).unwrap_or(0),
                stripped_fields: Vec::new(),
                removed_stale_chunks: 0,
            });
        }

        let project_uid = input.project_uid.trim().to_owned();
        let resource_type = input.resource_type.trim().to_ascii_lowercase();
        let resource_uid = input.resource_uid.trim().to_owned();
        if project_uid.is_empty() || resource_type.is_empty() || resource_uid.is_empty() {
            return Err(AiEmbeddingError::InvalidInput(
                "project_uid, resource_type, and resource_uid are required".to_owned(),
            ));
        }
        if input.source_version <= 0 {
            return Err(AiEmbeddingError::InvalidInput(
                "source_version must be > 0".to_owned(),
            ));
        }
        if state.active_model_uid.is_empty() {
            return Err(AiEmbeddingError::InvalidInput(
                "no active embedding model configured".to_owned(),
            ));
        }

        // Verify project exists and actor is a project member (or root_admin).
        let puid_lookup = project_uid.clone();
        let project_id: Option<i64> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL AND status != 'deleted'",
                    [&puid_lookup],
                    |r| r.get(0),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        let Some(project_id) = project_id else {
            return Err(AiEmbeddingError::NotFound(format!(
                "project not found: {project_uid}"
            )));
        };

        if !is_root_admin
            && !self
                .ai_context
                .is_project_member(actor_uid, &project_uid)
                .await?
        {
            self.audit_denied(
                actor_uid,
                request_id,
                "ai.embeddings.index",
                &format!("project_uid={project_uid} reason=not_project_member"),
            )
            .await;
            return Err(AiEmbeddingError::Forbidden(
                "actor is not a member of the project".to_owned(),
            ));
        }

        let model = self.ai_models.get_model(&state.active_model_uid).await?;
        if !model.enabled {
            return Err(AiEmbeddingError::Forbidden(
                "active embedding model is disabled".to_owned(),
            ));
        }
        let (_scheme, target_host, _port) = parse_url_parts(&model.base_url)?;

        // Enforce project AI outbound policy & strip sensitive/excluded fields BEFORE any external call.
        let raw_fields = input.fields.unwrap_or_default();
        let selected_resources = if raw_fields.is_empty() {
            Vec::new()
        } else {
            vec![SelectedResourceInput {
                project_uid: project_uid.clone(),
                resource_type: resource_type.clone(),
                resource_uid: resource_uid.clone(),
                fields: raw_fields.clone(),
            }]
        };
        let resolved = self
            .ai_context
            .resolve_context(
                actor_uid,
                is_root_admin,
                request_id,
                &project_uid,
                ResolveAiContextInput {
                    extra_project_uids: Vec::new(),
                    selected_resources,
                    target_host: Some(target_host),
                    previous_project_uid: None,
                },
            )
            .await?;

        let mut stripped_field_names: Vec<String> = Vec::new();
        let mut forbidden_values: Vec<String> = Vec::new();
        for sf in &resolved.stripped_fields {
            stripped_field_names.push(sf.field.clone());
            if let Some(val) = raw_fields.get(&sf.field) {
                collect_string_values(val, &mut forbidden_values);
            }
        }

        // Collect approved non-sensitive field text (if any).
        let mut approved_field_texts: Vec<String> = Vec::new();
        if let Some(sanitized) = resolved.sanitized_resources.first() {
            for val in sanitized.fields.values() {
                collect_string_values(val, &mut approved_field_texts);
            }
        }

        let mut prepared_chunks: Vec<(String, String)> = Vec::new();
        for ch in input.chunks {
            let cleaned = scrub_stripped_values(&ch.text, &forbidden_values);
            let trimmed = cleaned.trim().to_owned();
            if trimmed.is_empty() {
                continue;
            }
            let loc_str = serde_json::to_string(&ch.location).unwrap_or_else(|_| "{}".to_owned());
            prepared_chunks.push((trimmed, loc_str));
        }

        if prepared_chunks.is_empty() && !approved_field_texts.is_empty() {
            let joined = approved_field_texts.join(" ");
            let cleaned = scrub_stripped_values(&joined, &forbidden_values);
            if !cleaned.trim().is_empty() {
                prepared_chunks.push((cleaned.trim().to_owned(), "{}".to_owned()));
            }
        }

        if prepared_chunks.is_empty() {
            return Ok(IndexEmbeddingResult {
                indexed: 0,
                disabled: false,
                model_uid: model.model_uid,
                dimensions: usize::try_from(state.active_dimensions).unwrap_or(0),
                stripped_fields: stripped_field_names,
                removed_stale_chunks: 0,
            });
        }

        let texts: Vec<String> = prepared_chunks.iter().map(|(t, _)| t.clone()).collect();
        let vectors = self
            .call_embedding_endpoint(
                actor_uid,
                is_root_admin,
                request_id,
                &model.model_uid,
                &texts,
            )
            .await?;

        if vectors.len() != prepared_chunks.len() {
            return Err(AiEmbeddingError::Provider(format!(
                "embedding vector count mismatch: expected {}, got {}",
                prepared_chunks.len(),
                vectors.len()
            )));
        }

        let dims = vectors[0].len();
        if dims == 0 {
            return Err(AiEmbeddingError::Provider(
                "embedding provider returned 0-dimensional vector".to_owned(),
            ));
        }
        for v in &vectors {
            if v.len() != dims {
                return Err(AiEmbeddingError::DimensionMismatch {
                    expected: dims,
                    actual: v.len(),
                });
            }
        }
        if state.active_dimensions > 0 && state.active_dimensions != dims as i64 {
            return Err(AiEmbeddingError::DimensionMismatch {
                expected: state.active_dimensions as usize,
                actual: dims,
            });
        }

        let now = now_ms();
        let muid = model.model_uid.clone();
        let puid_db = project_uid.clone();
        let rtype_db = resource_type.clone();
        let ruid_db = resource_uid.clone();
        let src_ver = input.source_version;

        let mut rows_to_insert: Vec<PreparedChunkRow> = Vec::with_capacity(prepared_chunks.len());
        for (idx, ((snippet, loc_json), vec)) in
            prepared_chunks.into_iter().zip(vectors).enumerate()
        {
            let chunk_uid = gen_uid("chk")?;
            let content_hash = blake3_hex(snippet.as_bytes());
            let blob = pack_f32_le(&vec);
            let norm = l2_norm(&vec);
            rows_to_insert.push(PreparedChunkRow {
                chunk_uid,
                chunk_idx: idx as i64,
                content_hash,
                snippet,
                loc_json,
                blob,
                norm,
            });
        }

        let inserted_count = rows_to_insert.len();
        let dims_i64 = dims as i64;
        let removed_stale = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                // Record active_dimensions on first vector for this model.
                tx.execute(
                    "UPDATE embedding_index_state
                     SET active_dimensions = ?1, updated_at_ms = ?2
                     WHERE id = 1 AND active_model_uid = ?3 AND active_dimensions = 0",
                    params![dims_i64, now, muid],
                )?;

                // Remove older versions (and any duplicate rows for current version) for this resource+model.
                let removed = tx.execute(
                    "DELETE FROM search_embedding_chunks
                     WHERE project_id = ?1
                       AND resource_type = ?2
                       AND resource_uid = ?3
                       AND model_uid = ?4
                       AND source_version <= ?5",
                    params![project_id, rtype_db, ruid_db, muid, src_ver],
                )?;

                for row in rows_to_insert {
                    tx.execute(
                        "INSERT INTO search_embedding_chunks (
                            chunk_uid, project_id, project_uid, resource_type, resource_uid,
                            source_version, chunk_index, model_uid, dimensions, content_hash,
                            snippet_text, location_json, vector_blob, vector_norm,
                            created_at_ms, updated_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, ?5,
                            ?6, ?7, ?8, ?9, ?10,
                            ?11, ?12, ?13, ?14,
                            ?15, ?15
                         )",
                        params![
                            row.chunk_uid,
                            project_id,
                            puid_db,
                            rtype_db,
                            ruid_db,
                            src_ver,
                            row.chunk_idx,
                            muid,
                            dims_i64,
                            row.content_hash,
                            row.snippet,
                            row.loc_json,
                            row.blob,
                            row.norm,
                            now
                        ],
                    )?;
                }

                tx.commit()?;
                Ok(removed)
            })
            .await?;

        Ok(IndexEmbeddingResult {
            indexed: inserted_count,
            disabled: false,
            model_uid: model.model_uid,
            dimensions: dims,
            stripped_fields: stripped_field_names,
            removed_stale_chunks: removed_stale,
        })
    }

    pub async fn rebuild(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: RebuildEmbeddingsInput,
    ) -> Result<RebuildEmbeddingsResult, AiEmbeddingError> {
        let project_uid = input
            .project_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();

        let (cleared_chunks, index_version) = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let cleared = if let Some(ref puid) = project_uid {
                    tx.execute(
                        "DELETE FROM search_embedding_chunks WHERE project_uid = ?1",
                        params![puid],
                    )?
                } else {
                    tx.execute("DELETE FROM search_embedding_chunks", [])?
                };
                tx.execute(
                    "UPDATE embedding_index_state
                     SET index_version = index_version + 1,
                         updated_by_uid = ?1,
                         updated_at_ms = ?2
                     WHERE id = 1",
                    params![actor, now],
                )?;
                let ver: i64 = tx.query_row(
                    "SELECT index_version FROM embedding_index_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.embeddings.rebuilt', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "scope={} cleared_chunks={cleared} index_version={ver}",
                            project_uid.as_deref().unwrap_or("all")
                        ),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok((cleared, ver))
            })
            .await?;

        Ok(RebuildEmbeddingsResult {
            cleared_chunks,
            index_version,
        })
    }

    pub async fn hybrid_search(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        input: HybridSearchInput,
    ) -> Result<HybridSearchResponse, AiEmbeddingError> {
        let query_trimmed = input.query.trim().to_owned();
        let limit = input.limit.unwrap_or(20).clamp(1, 100);
        let batch_size = input
            .batch_size
            .unwrap_or(DEFAULT_BATCH_SIZE)
            .clamp(1, 1024);
        let max_candidate_bytes = input
            .max_candidate_bytes
            .unwrap_or(DEFAULT_MAX_CANDIDATE_BYTES)
            .clamp(MIN_CANDIDATE_BYTES, MAX_CANDIDATE_BYTES_CAP);
        let project_filter = input
            .project_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        // 1. Always run FTS5 keyword search (works even when embedding is disabled).
        let fts_resp = self
            .search_index
            .search(
                actor_uid,
                is_root_admin,
                SearchQuery {
                    q: query_trimmed.clone(),
                    project_uid: project_filter.clone(),
                    types: Vec::new(),
                    member_uid: None,
                    updated_after_ms: None,
                    updated_before_ms: None,
                    limit: (limit * 2).clamp(20, 100),
                    offset: 0,
                    skip_auto_sync: false,
                },
            )
            .await?;

        let state = self.get_config_meta_only().await?;
        let mut batches_scanned = 0usize;
        let mut candidate_bytes_peak = 0usize;
        let mut semantic_hits: Vec<(SemanticCandidate, String)> = Vec::new();
        let mut semantic_ran = false;

        // When scoped to a specific project, honor that project's outbound_data_policy.allow_external_model
        // before calling any external embedding endpoint (falling back to FTS5 keyword-only if disallowed).
        let mut external_model_allowed = true;
        if let Some(ref puid) = project_filter {
            match self
                .ai_context
                .get_project_config(actor_uid, is_root_admin, puid)
                .await
            {
                Ok(cfg) => {
                    if !cfg.outbound_data_policy.allow_external_model {
                        external_model_allowed = false;
                    }
                }
                Err(AiContextError::Forbidden(_) | AiContextError::NotFound(_)) => {
                    external_model_allowed = false;
                }
                Err(other) => return Err(AiEmbeddingError::Context(other)),
            }
        }

        // 2. Only invoke external embedding model & scan vectors when enabled == true and outbound policy allows.
        if state.enabled
            && external_model_allowed
            && !query_trimmed.is_empty()
            && !state.active_model_uid.is_empty()
            && state.active_dimensions > 0
        {
            let active_dims = state.active_dimensions as usize;
            let query_vecs = self
                .call_embedding_endpoint(
                    actor_uid,
                    is_root_admin,
                    request_id,
                    &state.active_model_uid,
                    std::slice::from_ref(&query_trimmed),
                )
                .await?;
            let query_vec = query_vecs
                .into_iter()
                .next()
                .ok_or_else(|| AiEmbeddingError::Provider("empty embedding response".to_owned()))?;
            if query_vec.len() != active_dims {
                return Err(AiEmbeddingError::DimensionMismatch {
                    expected: active_dims,
                    actual: query_vec.len(),
                });
            }
            let query_norm = l2_norm(&query_vec);
            semantic_ran = true;

            // Pre-load live authorized projects BEFORE scanning chunks into bounded `top_candidates`
            // so unauthorized chunks can never evict authorized hits.
            let actor_pre = actor_uid.to_owned();
            let pre_authorized_projects = self
                .pool
                .read(move |conn| {
                    load_live_authorized_projects(conn, &actor_pre, is_root_admin)
                        .map_err(DbError::from)
                })
                .await?;

            // Scan `search_embedding_chunks` in bounded batches, strictly isolated by
            // (model_uid, dimensions) and capped by `max_candidate_bytes`.
            let per_row_est = (active_dims * 4).saturating_add(512);
            let budget_rows = (max_candidate_bytes / per_row_est).max(1);
            let effective_batch_size = batch_size.min(budget_rows);
            let top_k_cap = (limit * 4).clamp(32, 200);

            let mut top_candidates: Vec<SemanticCandidate> = Vec::with_capacity(top_k_cap + 1);
            let mut last_id: i64 = 0;

            if !pre_authorized_projects.is_empty() {
                let mut sorted_auth_pids: Vec<i64> =
                    pre_authorized_projects.iter().copied().collect();
                sorted_auth_pids.sort_unstable();
                let pushdown_pids: Option<Arc<Vec<i64>>> = if sorted_auth_pids.len() <= 500 {
                    Some(Arc::new(sorted_auth_pids))
                } else {
                    None
                };

                loop {
                    let muid_q = state.active_model_uid.clone();
                    let dims_q = state.active_dimensions;
                    let puid_q = project_filter.clone();
                    let pids_q = pushdown_pids.clone();
                    let batch_lim = effective_batch_size as i64;
                    let after_id = last_id;

                    let rows: Vec<ChunkBatchRow> = self
                        .pool
                        .read(move |conn| {
                            let mut out = Vec::new();
                            if let Some(ref puid) = puid_q {
                                let mut stmt = conn.prepare(
                                    "SELECT id, project_id, project_uid, resource_type, resource_uid,
                                            source_version, updated_at_ms, snippet_text, location_json,
                                            vector_blob, vector_norm
                                     FROM search_embedding_chunks
                                     WHERE model_uid = ?1
                                       AND dimensions = ?2
                                       AND project_uid = ?3
                                       AND id > ?4
                                     ORDER BY id ASC
                                     LIMIT ?5",
                                )?;
                                let mapped = stmt.query_map(
                                    params![muid_q, dims_q, puid, after_id, batch_lim],
                                    |r| {
                                        Ok(ChunkBatchRow {
                                            row_id: r.get(0)?,
                                            project_id: r.get(1)?,
                                            project_uid: r.get(2)?,
                                            resource_type: r.get(3)?,
                                            resource_uid: r.get(4)?,
                                            source_version: r.get(5)?,
                                            updated_at_ms: r.get(6)?,
                                            snippet_text: r.get(7)?,
                                            location_json: r.get(8)?,
                                            vector_blob: r.get(9)?,
                                            vector_norm: r.get(10)?,
                                        })
                                    },
                                )?;
                                for item in mapped {
                                    out.push(item?);
                                }
                            } else if let Some(ref pids) = pids_q {
                                let placeholders: Vec<String> =
                                    (0..pids.len()).map(|i| format!("?{}", 4 + i)).collect();
                                let limit_param_idx = 4 + pids.len();
                                let sql = format!(
                                    "SELECT id, project_id, project_uid, resource_type, resource_uid,
                                            source_version, updated_at_ms, snippet_text, location_json,
                                            vector_blob, vector_norm
                                     FROM search_embedding_chunks
                                     WHERE model_uid = ?1
                                       AND dimensions = ?2
                                       AND id > ?3
                                       AND project_id IN ({})
                                     ORDER BY id ASC
                                     LIMIT ?{limit_param_idx}",
                                    placeholders.join(", ")
                                );
                                let mut sql_params: Vec<rusqlite::types::Value> =
                                    Vec::with_capacity(4 + pids.len());
                                sql_params.push(rusqlite::types::Value::Text(muid_q));
                                sql_params.push(rusqlite::types::Value::Integer(dims_q));
                                sql_params.push(rusqlite::types::Value::Integer(after_id));
                                for &pid in pids.iter() {
                                    sql_params.push(rusqlite::types::Value::Integer(pid));
                                }
                                sql_params.push(rusqlite::types::Value::Integer(batch_lim));
                                let mut stmt = conn.prepare(&sql)?;
                                let mapped = stmt.query_map(
                                    rusqlite::params_from_iter(sql_params),
                                    |r| {
                                        Ok(ChunkBatchRow {
                                            row_id: r.get(0)?,
                                            project_id: r.get(1)?,
                                            project_uid: r.get(2)?,
                                            resource_type: r.get(3)?,
                                            resource_uid: r.get(4)?,
                                            source_version: r.get(5)?,
                                            updated_at_ms: r.get(6)?,
                                            snippet_text: r.get(7)?,
                                            location_json: r.get(8)?,
                                            vector_blob: r.get(9)?,
                                            vector_norm: r.get(10)?,
                                        })
                                    },
                                )?;
                                for item in mapped {
                                    out.push(item?);
                                }
                            } else {
                                let mut stmt = conn.prepare(
                                    "SELECT id, project_id, project_uid, resource_type, resource_uid,
                                            source_version, updated_at_ms, snippet_text, location_json,
                                            vector_blob, vector_norm
                                     FROM search_embedding_chunks
                                     WHERE model_uid = ?1
                                       AND dimensions = ?2
                                       AND id > ?3
                                     ORDER BY id ASC
                                     LIMIT ?4",
                                )?;
                                let mapped = stmt.query_map(
                                    params![muid_q, dims_q, after_id, batch_lim],
                                    |r| {
                                        Ok(ChunkBatchRow {
                                            row_id: r.get(0)?,
                                            project_id: r.get(1)?,
                                            project_uid: r.get(2)?,
                                            resource_type: r.get(3)?,
                                            resource_uid: r.get(4)?,
                                            source_version: r.get(5)?,
                                            updated_at_ms: r.get(6)?,
                                            snippet_text: r.get(7)?,
                                            location_json: r.get(8)?,
                                            vector_blob: r.get(9)?,
                                            vector_norm: r.get(10)?,
                                        })
                                    },
                                )?;
                                for item in mapped {
                                    out.push(item?);
                                }
                            }
                            Ok(out)
                        })
                        .await?;

                    if rows.is_empty() {
                        break;
                    }

                    batches_scanned += 1;
                    let mut batch_bytes = 0usize;
                    for (processed_in_batch, row) in rows.into_iter().enumerate() {
                        let row_bytes = row
                            .vector_blob
                            .len()
                            .saturating_add(row.snippet_text.len())
                            .saturating_add(row.location_json.len())
                            .saturating_add(row.resource_uid.len())
                            .saturating_add(row.project_uid.len())
                            .saturating_add(64);
                        if processed_in_batch > 0
                            && batch_bytes.saturating_add(row_bytes) > max_candidate_bytes
                        {
                            // Stop this batch before exceeding `max_candidate_bytes`;
                            // next loop iteration resumes right after `last_id`.
                            break;
                        }
                        batch_bytes = batch_bytes.saturating_add(row_bytes);
                        last_id = row.row_id;

                        if !pre_authorized_projects.contains(&row.project_id) {
                            continue;
                        }

                        let Some(sim) = cosine_similarity_packed(
                            &query_vec,
                            query_norm,
                            &row.vector_blob,
                            row.vector_norm,
                        ) else {
                            continue;
                        };
                        if sim <= 0.0 {
                            continue;
                        }
                        insert_bounded_top_k(
                            &mut top_candidates,
                            SemanticCandidate {
                                project_id: row.project_id,
                                project_uid: row.project_uid,
                                resource_type: row.resource_type,
                                resource_uid: row.resource_uid,
                                source_version: row.source_version,
                                updated_at_ms: row.updated_at_ms,
                                snippet_text: row.snippet_text,
                                location_json: row.location_json,
                                score: sim,
                            },
                            top_k_cap,
                        );
                    }
                    candidate_bytes_peak = candidate_bytes_peak.max(batch_bytes);
                }
            }

            // 3. Post-recall live re-verification against live DB state:
            //    - Live project membership (immediate revocation)
            //    - Live resource existence & deleted_at_ms IS NULL
            //    - Live source_version freshness (chunk.source_version >= live_current_version)
            //    - Live table sensitivity upgrade invalidation for records
            let actor_s = actor_uid.to_owned();
            semantic_hits = self
                .pool
                .read(move |conn| {
                    let authorized_projects =
                        load_live_authorized_projects(conn, &actor_s, is_root_admin)?;
                    if authorized_projects.is_empty() {
                        return Ok(Vec::new());
                    }
                    let mut verified = Vec::new();
                    for cand in top_candidates {
                        if !authorized_projects.contains(&cand.project_id) {
                            continue;
                        }
                        let Some((live_title, live_version)) = verify_live_resource_version(
                            conn,
                            cand.project_id,
                            &cand.resource_type,
                            &cand.resource_uid,
                            cand.updated_at_ms,
                        )?
                        else {
                            continue;
                        };
                        if cand.source_version < live_version {
                            continue;
                        }
                        verified.push((cand, live_title));
                    }
                    Ok(verified)
                })
                .await?;
        }

        // 4. Merge FTS5 keyword hits and verified semantic hits into a unified hybrid result.
        let mut merged: HashMap<(String, String), HybridSearchHit> = HashMap::new();

        for hit in fts_resp.hits {
            let kw_norm = if hit.score > 0.0 {
                hit.score / (1.0 + hit.score)
            } else {
                0.0
            };
            let key = (hit.resource_type.clone(), hit.resource_uid.clone());
            merged
                .entry(key)
                .and_modify(|existing| {
                    if kw_norm > existing.keyword_score {
                        existing.keyword_score = kw_norm;
                        existing.hybrid_score = 0.4 * kw_norm + 0.6 * existing.semantic_score;
                    }
                })
                .or_insert_with(|| HybridSearchHit {
                    resource_type: hit.resource_type,
                    resource_uid: hit.resource_uid,
                    project_uid: hit.project_uid,
                    source_version: hit.content_version,
                    title: hit.title,
                    snippet: hit.snippet,
                    location_json: json!({ "anchor": hit.location_anchor }),
                    keyword_score: kw_norm,
                    semantic_score: 0.0,
                    hybrid_score: 0.4 * kw_norm,
                    matched_by: "keyword".to_owned(),
                });
        }

        for (cand, live_title) in semantic_hits {
            let sem_norm = cand.score.clamp(0.0, 1.0);
            let loc_val: Value =
                serde_json::from_str(&cand.location_json).unwrap_or_else(|_| json!({}));
            let key = (cand.resource_type.clone(), cand.resource_uid.clone());
            merged
                .entry(key)
                .and_modify(|existing| {
                    if sem_norm > existing.semantic_score {
                        existing.semantic_score = sem_norm;
                        existing.location_json = loc_val.clone();
                        existing.snippet = cand.snippet_text.clone();
                        existing.source_version = cand.source_version;
                        existing.hybrid_score = 0.4 * existing.keyword_score + 0.6 * sem_norm;
                        existing.matched_by = if existing.keyword_score > 0.0 {
                            "hybrid".to_owned()
                        } else {
                            "semantic".to_owned()
                        };
                    }
                })
                .or_insert_with(|| HybridSearchHit {
                    resource_type: cand.resource_type,
                    resource_uid: cand.resource_uid,
                    project_uid: cand.project_uid,
                    source_version: cand.source_version,
                    title: live_title,
                    snippet: cand.snippet_text,
                    location_json: loc_val,
                    keyword_score: 0.0,
                    semantic_score: sem_norm,
                    hybrid_score: 0.6 * sem_norm,
                    matched_by: "semantic".to_owned(),
                });
        }

        let mut hits: Vec<HybridSearchHit> = merged.into_values().collect();
        hits.sort_by(|a, b| {
            b.hybrid_score
                .partial_cmp(&a.hybrid_score)
                .unwrap_or(Ordering::Equal)
                .then_with(|| {
                    b.semantic_score
                        .partial_cmp(&a.semantic_score)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| {
                    b.keyword_score
                        .partial_cmp(&a.keyword_score)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| a.resource_uid.cmp(&b.resource_uid))
        });

        let total = hits.len();
        hits.truncate(limit);

        let mode = if semantic_ran { "hybrid" } else { "keyword" }.to_owned();
        Ok(HybridSearchResponse {
            query: query_trimmed,
            mode,
            embedding_enabled: state.enabled,
            active_model_uid: state.active_model_uid,
            active_dimensions: state.active_dimensions,
            index_version: state.index_version,
            batches_scanned,
            candidate_bytes_peak,
            max_candidate_bytes,
            total,
            hits,
        })
    }

    async fn call_embedding_endpoint(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        model_uid: &str,
        inputs: &[String],
    ) -> Result<Vec<Vec<f32>>, AiEmbeddingError> {
        let model = self.ai_models.get_model(model_uid).await?;
        if !model.enabled {
            return Err(AiEmbeddingError::Forbidden(
                "embedding model is disabled".to_owned(),
            ));
        }
        if !is_root_admin
            && model.allowed_member_mode == "restricted"
            && !model.allowed_member_uids.iter().any(|u| u == actor_uid)
        {
            self.audit_denied(
                actor_uid,
                request_id,
                "ai.embeddings.model_access",
                &format!("model_uid={} reason=member_not_allowed", model.model_uid),
            )
            .await;
            return Err(AiEmbeddingError::Forbidden(
                "actor is not authorized to use this embedding model".to_owned(),
            ));
        }
        let api_key = self
            .ai_models
            .decrypt_model_api_key(&model.model_uid)
            .await?;
        let policy = self.ai_models.load_outbound_policy().await?;

        let base = model.base_url.trim_end_matches('/');
        let url = format!("{base}/embeddings");
        let (_scheme, host, port) = parse_url_parts(&url)?;
        let ips = resolve_host_ips(&host, port).await?;
        let chain = [(url.as_str(), ips.as_slice())];
        if let Err(err) = validate_redirect_chain(&chain, &policy) {
            let msg = err.to_string();
            self.audit_denied(actor_uid, request_id, "ai.embeddings.outbound", &msg)
                .await;
            return Err(AiEmbeddingError::OutboundDenied(msg));
        }

        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let timeout_ms = u64::try_from(model.timeout_ms)
            .unwrap_or(15_000)
            .clamp(1_000, 60_000);
        let client = build_pinned_http_client(&host, port, &ips, Duration::from_millis(timeout_ms))
            .map_err(|e| AiEmbeddingError::Provider(scrub_api_key(&e.to_string(), &api_key)))?;

        let req_body = json!({
            "model": model.model_id,
            "input": inputs,
        });

        let req_bytes = serde_json::to_vec(&req_body).map_err(|e| {
            AiEmbeddingError::InvalidInput(format!("failed to serialize embedding request: {e}"))
        })?;

        let resp = client
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {api_key}"))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(req_bytes)
            .send()
            .await
            .map_err(|e| AiEmbeddingError::Provider(scrub_api_key(&e.to_string(), &api_key)))?;

        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| AiEmbeddingError::Provider(scrub_api_key(&e.to_string(), &api_key)))?;

        if !status.is_success() {
            let preview = String::from_utf8_lossy(&bytes);
            return Err(AiEmbeddingError::Provider(format!(
                "embedding endpoint returned HTTP {}: {}",
                status.as_u16(),
                scrub_api_key(&preview, &api_key)
            )));
        }

        let parsed: Value = serde_json::from_slice(&bytes)
            .map_err(|e| AiEmbeddingError::Provider(format!("invalid embedding JSON: {e}")))?;

        let data = parsed
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AiEmbeddingError::Provider("embedding response missing 'data' array".to_owned())
            })?;

        let mut indexed_vecs: Vec<(usize, Vec<f32>)> = Vec::with_capacity(data.len());
        for (pos, item) in data.iter().enumerate() {
            let idx = item
                .get("index")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(pos);
            let arr = item
                .get("embedding")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    AiEmbeddingError::Provider(
                        "embedding item missing 'embedding' array".to_owned(),
                    )
                })?;
            let mut vec = Vec::with_capacity(arr.len());
            for num in arr {
                let f = num.as_f64().ok_or_else(|| {
                    AiEmbeddingError::Provider("non-numeric element in embedding vector".to_owned())
                })? as f32;
                if !f.is_finite() {
                    return Err(AiEmbeddingError::Provider(
                        "non-finite value in embedding vector".to_owned(),
                    ));
                }
                vec.push(f);
            }
            indexed_vecs.push((idx, vec));
        }

        indexed_vecs.sort_by_key(|(idx, _)| *idx);
        Ok(indexed_vecs.into_iter().map(|(_, v)| v).collect())
    }

    async fn audit_denied(&self, actor_uid: &str, request_id: &str, action: &str, detail: &str) {
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let act = action.to_owned();
        let safe = redact_secrets(detail);
        let _ = self
            .pool
            .write(move |conn| {
                record_denied_audit(conn, &rid, &actor, &act, &safe)?;
                Ok(())
            })
            .await;
    }
}

fn insert_bounded_top_k(buf: &mut Vec<SemanticCandidate>, cand: SemanticCandidate, cap: usize) {
    if buf.len() < cap {
        buf.push(cand);
        return;
    }
    // Find current minimum score element and replace it if candidate is strictly better.
    if let Some((min_idx, min_item)) = buf
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.score.partial_cmp(&b.score).unwrap_or(Ordering::Equal))
        && cand.score > min_item.score
    {
        buf[min_idx] = cand;
    }
}

fn load_live_authorized_projects(
    conn: &Connection,
    actor_uid: &str,
    is_root_admin: bool,
) -> Result<HashSet<i64>, rusqlite::Error> {
    let mut set = HashSet::new();
    if is_root_admin {
        let mut stmt = conn.prepare(
            "SELECT id FROM projects WHERE deleted_at_ms IS NULL AND status != 'deleted'",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        for r in rows {
            set.insert(r?);
        }
        return Ok(set);
    }
    let (eff_subject, _) = resolve_effective_membership_subject(conn, actor_uid)?;
    let mut stmt = conn.prepare(
        "SELECT pm.project_id
         FROM project_memberships pm
         JOIN projects p ON p.id = pm.project_id
         WHERE pm.subject_uid = ?1
           AND p.deleted_at_ms IS NULL
           AND p.status != 'deleted'",
    )?;
    let rows = stmt.query_map(params![eff_subject], |r| r.get::<_, i64>(0))?;
    for r in rows {
        set.insert(r?);
    }
    Ok(set)
}

fn verify_live_resource_version(
    conn: &Connection,
    project_id: i64,
    resource_type: &str,
    resource_uid: &str,
    chunk_updated_at_ms: i64,
) -> Result<Option<(String, i64)>, rusqlite::Error> {
    match resource_type {
        "doc" => conn
            .query_row(
                "SELECT title, current_version
                 FROM doc_documents
                 WHERE doc_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        "task" => conn
            .query_row(
                "SELECT title, version
                 FROM tasks
                 WHERE task_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        "table" => conn
            .query_row(
                "SELECT name, schema_version
                 FROM tbl_tables
                 WHERE table_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        "record" | "table_record" | "tbl_record" => {
            let rec: Option<(i64, String, i64, i64)> = conn
                .query_row(
                    "SELECT t.id, r.record_uid, r.version, t.updated_at_ms
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE r.record_uid = ?1
                       AND t.project_id = ?2
                       AND r.deleted_at_ms IS NULL
                       AND t.deleted_at_ms IS NULL",
                    params![resource_uid, project_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((table_id, rec_uid, rec_ver, table_updated_at_ms)) = rec else {
                return Ok(None);
            };
            let mut fstmt = conn.prepare(
                "SELECT config_json, updated_at_ms
                 FROM tbl_fields
                 WHERE table_id = ?1 AND deleted_at_ms IS NULL",
            )?;
            let field_rows = fstmt.query_map([table_id], |fr| {
                Ok((fr.get::<_, String>(0)?, fr.get::<_, i64>(1)?))
            })?;
            let mut has_sensitive_field = false;
            let mut max_sensitive_updated_at_ms = table_updated_at_ms;
            for fr in field_rows {
                let (cfg_json, field_updated_at_ms) = fr?;
                if let Ok(cfg) = serde_json::from_str::<Value>(&cfg_json) {
                    let is_sensitive = cfg
                        .get("sensitive")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                        || cfg.get("ai_send").and_then(Value::as_bool) == Some(false)
                        || cfg
                            .get("sensitive_policy")
                            .and_then(|p| p.get("enabled"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                    if is_sensitive {
                        has_sensitive_field = true;
                        max_sensitive_updated_at_ms =
                            max_sensitive_updated_at_ms.max(field_updated_at_ms);
                    }
                }
            }
            if has_sensitive_field && chunk_updated_at_ms < max_sensitive_updated_at_ms {
                return Ok(None);
            }
            Ok(Some((rec_uid, rec_ver)))
        }
        "file" => conn
            .query_row(
                "SELECT name, current_version
                 FROM files
                 WHERE file_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        "workbook" => conn
            .query_row(
                "SELECT name, current_version
                 FROM wb_workbooks
                 WHERE workbook_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        "project" => conn
            .query_row(
                "SELECT name, 1
                 FROM projects
                 WHERE project_uid = ?1 AND id = ?2 AND deleted_at_ms IS NULL AND status != 'deleted'",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        "comment" => conn
            .query_row(
                "SELECT body, CASE WHEN edited_at_ms IS NOT NULL THEN 2 ELSE 1 END
                 FROM comments
                 WHERE comment_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![resource_uid, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional(),
        _ => Ok(None),
    }
}
