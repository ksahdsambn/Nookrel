use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::{DbError, DbPool};

const MAX_FILE_EXTRACT_BYTES: usize = 256 * 1024;

#[derive(Debug, Error)]
pub enum SearchError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("invalid query: {0}")]
    InvalidQuery(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    pub project_uid: Option<String>,
    pub types: Vec<String>,
    pub member_uid: Option<String>,
    pub updated_after_ms: Option<i64>,
    pub updated_before_ms: Option<i64>,
    pub limit: usize,
    pub offset: usize,
    /// When true, skips automatic incremental sync before querying (useful for testing
    /// real-time permission revocation against a not-yet-purged FTS5 index).
    #[serde(default)]
    pub skip_auto_sync: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub item_key: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub parent_uid: String,
    pub project_uid: String,
    pub title: String,
    pub snippet: String,
    pub content_version: i64,
    pub location_anchor: String,
    pub author_uid: String,
    pub updated_at_ms: i64,
    pub index_version: i64,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub query: String,
    pub mode: String,
    pub embedding_enabled: bool,
    pub index_version: i64,
    pub total: usize,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchIndexStatus {
    pub index_version: i64,
    pub indexed_count: i64,
    pub last_rebuilt_at_ms: i64,
    pub last_sync_at_ms: i64,
    pub embedding_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchRebuildResult {
    pub index_version: i64,
    pub indexed_count: i64,
    pub rebuilt_at_ms: i64,
}

#[derive(Debug, Clone)]
struct IndexItemInput {
    item_key: String,
    resource_type: String,
    resource_uid: String,
    parent_uid: String,
    project_id: i64,
    project_uid: String,
    content_version: i64,
    location_anchor: String,
    title_raw: String,
    body_raw: String,
    author_uid: String,
    updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SearchSourceWatermark {
    index_version: i64,
    max_biz_id: i64,
    table_markers: [(i64, i64, i64); 10],
}

fn read_search_source_watermark(
    conn: &Connection,
    index_version: i64,
) -> Result<SearchSourceWatermark, rusqlite::Error> {
    let max_biz_id: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(id), 0) FROM business_events",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let q_max = |sql: &str| -> Result<i64, rusqlite::Error> {
        Ok(conn
            .query_row(sql, [], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten()
            .unwrap_or(0))
    };
    let table_markers = [
        (
            q_max("SELECT MAX(id) FROM projects")?,
            q_max("SELECT MAX(updated_at_ms) FROM projects")?,
            q_max("SELECT MAX(COALESCE(deleted_at_ms, 0)) FROM projects")?,
        ),
        (
            q_max("SELECT MAX(id) FROM tasks")?,
            q_max("SELECT updated_at_ms FROM tasks ORDER BY updated_at_ms DESC LIMIT 1")?,
            q_max("SELECT MAX(id) FROM tasks WHERE deleted_at_ms IS NOT NULL")?,
        ),
        (
            q_max("SELECT MAX(id) FROM doc_documents")?,
            q_max("SELECT updated_at_ms FROM doc_documents ORDER BY updated_at_ms DESC LIMIT 1")?,
            q_max("SELECT MAX(id) FROM doc_deltas")?,
        ),
        (
            q_max("SELECT MAX(id) FROM doc_blocks")?,
            q_max("SELECT COUNT(1) FROM doc_documents WHERE deleted_at_ms IS NULL")?,
            0,
        ),
        (
            q_max("SELECT MAX(id) FROM tbl_tables")?,
            q_max("SELECT MAX(updated_at_ms) FROM tbl_tables")?,
            q_max("SELECT MAX(id) FROM tbl_fields")?,
        ),
        (
            q_max("SELECT MAX(id) FROM tbl_records")?,
            q_max("SELECT updated_at_ms FROM tbl_records ORDER BY updated_at_ms DESC LIMIT 1")?,
            q_max(
                "SELECT deleted_at_ms FROM tbl_records WHERE deleted_at_ms IS NOT NULL ORDER BY deleted_at_ms DESC LIMIT 1",
            )?,
        ),
        (
            q_max("SELECT MAX(id) FROM comments")?,
            q_max("SELECT updated_at_ms FROM comments ORDER BY updated_at_ms DESC LIMIT 1")?,
            q_max("SELECT MAX(id) FROM comments WHERE deleted_at_ms IS NOT NULL")?,
        ),
        (
            q_max("SELECT MAX(id) FROM files")?,
            q_max("SELECT updated_at_ms FROM files ORDER BY updated_at_ms DESC LIMIT 1")?,
            q_max("SELECT MAX(id) FROM file_versions")?,
        ),
        (
            q_max("SELECT MAX(id) FROM wb_workbooks")?,
            q_max("SELECT updated_at_ms FROM wb_workbooks ORDER BY updated_at_ms DESC LIMIT 1")?,
            q_max("SELECT MAX(id) FROM wb_chunks")?,
        ),
        (q_max("SELECT MAX(rowid) FROM search_index_items")?, 0, 0),
    ];
    Ok(SearchSourceWatermark {
        index_version,
        max_biz_id,
        table_markers,
    })
}

#[derive(Clone)]
pub struct SearchIndexService {
    pool: Arc<DbPool>,
    file_root_dir: PathBuf,
    dirty_generation: Arc<std::sync::atomic::AtomicU64>,
    synced_state: Arc<std::sync::Mutex<Option<(u64, SearchSourceWatermark)>>>,
}

impl SearchIndexService {
    pub fn new(pool: Arc<DbPool>, state_dir: impl AsRef<Path>) -> Self {
        Self {
            pool,
            file_root_dir: state_dir.as_ref().join("files_private"),
            dirty_generation: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            synced_state: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Flag the search index as dirty so the next `search()` or background sync runs an incremental update.
    pub fn mark_dirty(&self) {
        self.dirty_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub async fn is_root_admin(&self, user_uid: &str) -> Result<bool, SearchError> {
        let uid = user_uid.to_owned();
        self.pool
            .read(move |conn| {
                let ok: Option<i64> = conn
                    .query_row(
                        "SELECT 1
                         FROM team_memberships tm
                         JOIN users u ON u.id = tm.user_id
                         WHERE u.user_uid = ?1
                           AND u.status = 'active'
                           AND u.account_kind = 'human'
                           AND tm.role = 'root_admin'
                         LIMIT 1",
                        params![uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(ok.is_some())
            })
            .await
            .map_err(SearchError::Db)
    }

    /// Return current FTS5 index metadata and status.
    /// For non-root-admin callers, `indexed_count` is strictly scoped to authorized projects.
    pub async fn status(
        &self,
        actor_uid: &str,
        actor_is_root_admin: bool,
    ) -> Result<SearchIndexStatus, SearchError> {
        let actor_uid_s = actor_uid.to_string();
        self.pool
            .read(move |conn| {
                let (index_version, last_rebuilt_at_ms, last_sync_at_ms, emb): (
                    i64,
                    i64,
                    i64,
                    i64,
                ) = conn.query_row(
                    "SELECT index_version, last_rebuilt_at_ms, last_sync_at_ms, embedding_enabled
                     FROM search_index_meta WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
                let indexed_count: i64 = if actor_is_root_admin {
                    conn.query_row("SELECT COUNT(*) FROM search_index_items", [], |r| r.get(0))?
                } else {
                    let authorized_projects = load_authorized_projects(conn, &actor_uid_s, false)?;
                    if authorized_projects.is_empty() {
                        0
                    } else {
                        let mut pids: Vec<i64> = authorized_projects.keys().copied().collect();
                        pids.sort_unstable();
                        let placeholders: Vec<String> =
                            (1..=pids.len()).map(|idx| format!("?{idx}")).collect();
                        let sql = format!(
                            "SELECT COUNT(*) FROM search_index_items WHERE project_id IN ({})",
                            placeholders.join(", ")
                        );
                        conn.query_row(&sql, rusqlite::params_from_iter(pids), |r| r.get(0))?
                    }
                };
                Ok(SearchIndexStatus {
                    index_version,
                    indexed_count,
                    last_rebuilt_at_ms,
                    last_sync_at_ms,
                    embedding_enabled: emb != 0,
                })
            })
            .await
            .map_err(SearchError::Db)
    }

    /// Incrementally synchronize all 7 resource types into `search_index_items` (and FTS5 via triggers).
    /// Skips acquiring the writer thread and skips disk file reads completely when no dirty generation
    /// or indexed SQLite source watermark has changed since the previous sync.
    pub async fn sync_incremental(&self) -> Result<i64, SearchError> {
        let obs_gen = self
            .dirty_generation
            .load(std::sync::atomic::Ordering::Acquire);
        let prev_synced = self
            .synced_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let probe = self
            .pool
            .read(
                move |conn| -> Result<(i64, i64, bool, bool, SearchSourceWatermark), DbError> {
                    let (index_version, last_sync_at_ms): (i64, i64) = conn.query_row(
                        "SELECT index_version, last_sync_at_ms FROM search_index_meta WHERE id = 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    let wm = read_search_source_watermark(conn, index_version)?;
                    if last_sync_at_ms > 0
                        && let Some((prev_gen, ref prev_wm)) = prev_synced
                        && prev_gen == obs_gen
                        && prev_wm == &wm
                    {
                        return Ok((index_version, last_sync_at_ms, true, false, wm));
                    }
                    let is_large = conn
                        .query_row(
                            "SELECT 1 FROM search_index_items LIMIT 1 OFFSET 2000",
                            [],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?
                        .is_some();
                    if is_large && last_sync_at_ms > 0 {
                        let cutoff = last_sync_at_ms.saturating_sub(2_000);
                        let dirty = has_changes_since(conn, cutoff)?;
                        return Ok((index_version, last_sync_at_ms, true, dirty, wm));
                    }
                    Ok((index_version, last_sync_at_ms, false, true, wm))
                },
            )
            .await
            .map_err(SearchError::Db)?;

        let (_index_version, last_sync_at_ms, use_delta, dirty, probe_wm) = probe;
        if !dirty {
            *self.synced_state.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((obs_gen, probe_wm));
            return Ok(0);
        }

        let file_root = self.file_root_dir.clone();
        let (count, post_wm) = self
            .pool
            .write(move |conn| {
                let now = now_ms();
                let (index_version, cur_last_sync): (i64, i64) = conn.query_row(
                    "SELECT index_version, last_sync_at_ms FROM search_index_meta WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let count = if use_delta && cur_last_sync > 0 {
                    let cutoff = cur_last_sync.min(last_sync_at_ms).saturating_sub(2_000);
                    sync_delta_since(conn, &file_root, cutoff, index_version, now)?
                } else {
                    let items = collect_all_index_items(conn, &file_root)?;
                    apply_incremental_sync(conn, &items, index_version, now)?
                };
                conn.execute(
                    "UPDATE search_index_meta SET last_sync_at_ms = ?1 WHERE id = 1",
                    params![now],
                )?;
                let wm = read_search_source_watermark(conn, index_version)?;
                Ok((count, wm))
            })
            .await
            .map_err(SearchError::Db)?;

        let cur_gen = self
            .dirty_generation
            .load(std::sync::atomic::Ordering::Acquire);
        if cur_gen == obs_gen {
            *self.synced_state.lock().unwrap_or_else(|e| e.into_inner()) = Some((obs_gen, post_wm));
        }
        Ok(count)
    }

    /// Full FTS5 index rebuild: bumps `index_version`, wipes `search_index_items`, and rebuilds all items.
    pub async fn rebuild_all(&self) -> Result<SearchRebuildResult, SearchError> {
        self.mark_dirty();
        let file_root = self.file_root_dir.clone();
        self.pool
            .write(move |conn| {
                let now = now_ms();
                conn.execute(
                    "UPDATE search_index_meta
                     SET index_version = index_version + 1,
                         last_rebuilt_at_ms = ?1,
                         last_sync_at_ms = ?1
                     WHERE id = 1",
                    params![now],
                )?;
                let index_version: i64 = conn.query_row(
                    "SELECT index_version FROM search_index_meta WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                conn.execute("DELETE FROM search_index_items", [])?;
                let items = collect_all_index_items(conn, &file_root)?;
                let tx = conn.unchecked_transaction()?;
                for item in &items {
                    upsert_item(&tx, item, index_version, now)?;
                }
                tx.commit()?;
                Ok(SearchRebuildResult {
                    index_version,
                    indexed_count: items.len() as i64,
                    rebuilt_at_ms: now,
                })
            })
            .await
            .map_err(SearchError::Db)
    }

    /// Execute keyword FTS5 search with CJK bigram + single-char fallback + English word + prefix +
    /// title weighting + exact phrase re-verification + real-time authorization & sensitive-field re-check.
    pub async fn search(
        &self,
        actor_uid: &str,
        actor_is_root_admin: bool,
        query: SearchQuery,
    ) -> Result<SearchResponse, SearchError> {
        let trimmed = query.q.trim().to_string();
        if !query.skip_auto_sync {
            self.sync_incremental().await?;
        }
        let actor_uid_s = actor_uid.to_string();
        self.pool
            .read(move |conn| {
                let (index_version, emb): (i64, i64) = conn.query_row(
                    "SELECT index_version, embedding_enabled FROM search_index_meta WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;

                if trimmed.is_empty() {
                    return Ok(SearchResponse {
                        query: trimmed,
                        mode: "keyword".to_string(),
                        embedding_enabled: emb != 0,
                        index_version,
                        total: 0,
                        hits: Vec::new(),
                    });
                }

                let parsed = parse_search_query(&trimmed);
                if parsed.fts_expr.is_empty() {
                    return Ok(SearchResponse {
                        query: trimmed,
                        mode: "keyword".to_string(),
                        embedding_enabled: emb != 0,
                        index_version,
                        total: 0,
                        hits: Vec::new(),
                    });
                }

                // Real-time authorized project set for actor
                let authorized_projects =
                    load_authorized_projects(conn, &actor_uid_s, actor_is_root_admin)?;
                if authorized_projects.is_empty() {
                    return Ok(SearchResponse {
                        query: trimmed,
                        mode: "keyword".to_string(),
                        embedding_enabled: emb != 0,
                        index_version,
                        total: 0,
                        hits: Vec::new(),
                    });
                }

                let allowed_types: HashSet<String> = query
                    .types
                    .iter()
                    .map(|t| t.trim().to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect();

                // Query FTS5 with title weight 10.0 vs body weight 1.0.
                // Push authorization and filter predicates into SQL BEFORE LIMIT 500 so
                // unauthorized projects or filtered-out resources never crowd out authorized hits.
                let mut sql = String::from(
                    "SELECT s.item_key, s.resource_type, s.resource_uid, s.parent_uid,
                            s.project_id, s.project_uid, s.content_version, s.location_anchor,
                            s.title_raw, s.body_raw, s.author_uid, s.updated_at_ms, s.index_version,
                            bm25(search_fts, 10.0, 1.0) AS rank_score
                     FROM search_fts
                     JOIN search_index_items s ON s.id = search_fts.rowid
                     WHERE search_fts MATCH ?1",
                );
                let mut sql_params: Vec<rusqlite::types::Value> =
                    vec![rusqlite::types::Value::Text(parsed.fts_expr.clone())];

                let mut auth_pids: Vec<i64> = authorized_projects.keys().copied().collect();
                auth_pids.sort_unstable();
                let pid_placeholders: Vec<String> = auth_pids
                    .iter()
                    .map(|&pid| {
                        sql_params.push(rusqlite::types::Value::Integer(pid));
                        format!("?{}", sql_params.len())
                    })
                    .collect();
                sql.push_str(&format!(
                    " AND s.project_id IN ({})",
                    pid_placeholders.join(", ")
                ));

                if let Some(ref puid) = query.project_uid
                    && !puid.is_empty()
                {
                    sql_params.push(rusqlite::types::Value::Text(puid.clone()));
                    sql.push_str(&format!(" AND s.project_uid = ?{}", sql_params.len()));
                }
                if !allowed_types.is_empty() {
                    let mut sorted_types: Vec<String> = allowed_types.iter().cloned().collect();
                    sorted_types.sort();
                    let type_placeholders: Vec<String> = sorted_types
                        .iter()
                        .map(|t| {
                            sql_params.push(rusqlite::types::Value::Text(t.clone()));
                            format!("?{}", sql_params.len())
                        })
                        .collect();
                    sql.push_str(&format!(
                        " AND s.resource_type IN ({})",
                        type_placeholders.join(", ")
                    ));
                }
                if let Some(ref member) = query.member_uid
                    && !member.is_empty()
                {
                    sql_params.push(rusqlite::types::Value::Text(member.clone()));
                    sql.push_str(&format!(" AND s.author_uid = ?{}", sql_params.len()));
                }
                if let Some(after) = query.updated_after_ms {
                    sql_params.push(rusqlite::types::Value::Integer(after));
                    sql.push_str(&format!(" AND s.updated_at_ms >= ?{}", sql_params.len()));
                }
                if let Some(before) = query.updated_before_ms {
                    sql_params.push(rusqlite::types::Value::Integer(before));
                    sql.push_str(&format!(" AND s.updated_at_ms <= ?{}", sql_params.len()));
                }
                sql.push_str(" ORDER BY rank_score ASC, s.updated_at_ms DESC LIMIT 500");

                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params_from_iter(sql_params), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, String>(10)?,
                        r.get::<_, i64>(11)?,
                        r.get::<_, i64>(12)?,
                        r.get::<_, f64>(13)?,
                    ))
                })?;

                let mut verified_hits: Vec<SearchHit> = Vec::new();
                for row_res in rows {
                    let (
                        item_key,
                        resource_type,
                        resource_uid,
                        parent_uid,
                        project_id,
                        project_uid,
                        content_version,
                        location_anchor,
                        title_raw,
                        body_raw,
                        author_uid,
                        updated_at_ms,
                        item_index_version,
                        rank_score,
                    ) = row_res?;

                    // 1. Real-time project membership check
                    let Some(project_role) = authorized_projects.get(&project_id) else {
                        continue;
                    };

                    // 2. Real-time existence, file surface policy, and sensitive-field re-check
                    let Some((live_title, live_body, live_version)) = verify_live_resource(
                        conn,
                        &actor_uid_s,
                        actor_is_root_admin,
                        project_role,
                        &resource_type,
                        &resource_uid,
                        &parent_uid,
                        &location_anchor,
                        &title_raw,
                        &body_raw,
                        content_version,
                    )?
                    else {
                        continue;
                    };

                    // 3. Exact phrase & contiguous CJK substring re-verification against original text
                    if !verify_exact_substrings(
                        &live_title,
                        &live_body,
                        &parsed.required_substrings,
                    ) {
                        continue;
                    }

                    // If live text changed (e.g. a field became sensitive or doc/task edited),
                    // re-verify all query tokens via token equality or Latin prefix match (>= 2 chars).
                    if live_title != title_raw || live_body != body_raw {
                        let live_title_toks = tokenize_for_index(&live_title);
                        let live_body_toks = tokenize_for_index(&live_body);
                        let live_tokens: Vec<&str> = live_title_toks
                            .split_whitespace()
                            .chain(live_body_toks.split_whitespace())
                            .collect();
                        if !parsed.required_tokens.iter().all(|(tok, allow_prefix)| {
                            live_tokens.iter().any(|&lt| {
                                lt == tok.as_str()
                                    || (*allow_prefix && lt.starts_with(tok.as_str()))
                            })
                        }) {
                            continue;
                        }
                    }

                    let snippet = build_snippet(&live_title, &live_body, &trimmed);
                    verified_hits.push(SearchHit {
                        item_key,
                        resource_type,
                        resource_uid,
                        parent_uid,
                        project_uid,
                        title: live_title,
                        snippet,
                        content_version: live_version,
                        location_anchor,
                        author_uid,
                        updated_at_ms,
                        index_version: item_index_version,
                        score: -rank_score,
                    });
                }

                let total = verified_hits.len();
                let limit = query.limit.clamp(1, 100);
                let offset = query.offset.min(total);
                let hits = verified_hits.into_iter().skip(offset).take(limit).collect();

                Ok(SearchResponse {
                    query: trimmed,
                    mode: "keyword".to_string(),
                    embedding_enabled: emb != 0,
                    index_version,
                    total,
                    hits,
                })
            })
            .await
            .map_err(SearchError::Db)
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

/// Tokenize text for FTS5 indexing:
/// - CJK runs: emit both every single character (single-char fallback) and every adjacent bigram.
/// - Latin/ASCII alphanumeric runs: emit lowercased word (supports native prefix matching).
pub fn tokenize_for_index(text: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if is_cjk(ch) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run = &chars[start..i];
            for &c in run {
                tokens.push(c.to_string());
            }
            for win in run.windows(2) {
                let mut bg = String::with_capacity(8);
                bg.push(win[0]);
                bg.push(win[1]);
                tokens.push(bg);
            }
        } else if ch.is_alphanumeric() {
            let start = i;
            while i < chars.len()
                && !is_cjk(chars[i])
                && (chars[i].is_alphanumeric() || chars[i] == '_')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_lowercase();
            if !word.is_empty() {
                tokens.push(word);
            }
        } else {
            i += 1;
        }
    }
    tokens.join(" ")
}

struct ParsedSearchQuery {
    fts_expr: String,
    required_substrings: Vec<String>,
    /// Required tokens as `(token, allow_prefix)` matching FTS5 prefix semantics.
    required_tokens: Vec<(String, bool)>,
}

fn parse_search_query(raw: &str) -> ParsedSearchQuery {
    let mut fts_clauses: Vec<String> = Vec::new();
    let mut required_substrings: Vec<String> = Vec::new();
    let mut required_tokens: Vec<(String, bool)> = Vec::new();

    // Extract quoted phrases ("..." or “...”) and unquoted segments
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' || ch == '“' {
            let closing = if ch == '"' { '"' } else { '”' };
            i += 1;
            let start = i;
            while i < chars.len() && chars[i] != closing && chars[i] != '"' {
                i += 1;
            }
            let phrase: String = chars[start..i].iter().collect();
            if i < chars.len() {
                i += 1;
            }
            let phrase_trimmed = phrase.trim();
            if !phrase_trimmed.is_empty() {
                required_substrings.push(phrase_trimmed.to_lowercase());
                push_segment_clauses(
                    phrase_trimmed,
                    false,
                    &mut fts_clauses,
                    &mut required_tokens,
                    &mut Vec::new(),
                );
            }
        } else if ch.is_whitespace() {
            i += 1;
        } else {
            let start = i;
            while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '"' && chars[i] != '“'
            {
                i += 1;
            }
            let raw_term: String = chars[start..i].iter().collect();
            let explicit_prefix = raw_term.ends_with('*');
            let term = raw_term.trim_end_matches('*');
            if !term.is_empty() {
                push_segment_clauses(
                    term,
                    explicit_prefix,
                    &mut fts_clauses,
                    &mut required_tokens,
                    &mut required_substrings,
                );
            }
        }
    }

    ParsedSearchQuery {
        fts_expr: fts_clauses.join(" AND "),
        required_substrings,
        required_tokens,
    }
}

fn push_segment_clauses(
    segment: &str,
    explicit_prefix: bool,
    fts_clauses: &mut Vec<String>,
    required_tokens: &mut Vec<(String, bool)>,
    required_substrings: &mut Vec<String>,
) {
    let chars: Vec<char> = segment.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if is_cjk(ch) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run = &chars[start..i];
            if run.len() == 1 {
                let s = run[0].to_string();
                fts_clauses.push(format!("\"{}\"", s));
                required_tokens.push((s, false));
            } else {
                // Multi-char CJK: match all bigrams in FTS5 AND require contiguous substring in original text
                let full_cjk: String = run.iter().collect();
                required_substrings.push(full_cjk);
                for win in run.windows(2) {
                    let mut bg = String::with_capacity(8);
                    bg.push(win[0]);
                    bg.push(win[1]);
                    fts_clauses.push(format!("\"{}\"", bg));
                    required_tokens.push((bg, false));
                }
            }
        } else if ch.is_alphanumeric() {
            let start = i;
            while i < chars.len()
                && !is_cjk(chars[i])
                && (chars[i].is_alphanumeric() || chars[i] == '_')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_lowercase();
            if !word.is_empty() {
                // Support both explicit `foo*` and natural prefix matching on Latin tokens >= 2 chars
                let allow_prefix = explicit_prefix || word.chars().count() >= 2;
                if allow_prefix {
                    fts_clauses.push(format!("\"{}\"*", word));
                } else {
                    fts_clauses.push(format!("\"{}\"", word));
                }
                required_tokens.push((word, allow_prefix));
            }
        } else {
            i += 1;
        }
    }
}

fn verify_exact_substrings(title: &str, body: &str, required: &[String]) -> bool {
    if required.is_empty() {
        return true;
    }
    let title_lower = title.to_lowercase();
    let body_lower = body.to_lowercase();
    required
        .iter()
        .all(|sub| title_lower.contains(sub) || body_lower.contains(sub))
}

fn build_snippet(title: &str, body: &str, query: &str) -> String {
    let source = if !body.trim().is_empty() { body } else { title };
    let clean = source.replace(['\n', '\r'], " ");
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= 140 {
        return clean;
    }
    let q_clean = query.trim_matches(|c| c == '"' || c == '“' || c == '”' || c == '*');
    let lower_source = clean.to_lowercase();
    let lower_q = q_clean.to_lowercase();
    if let Some(byte_pos) = lower_source.find(&lower_q) {
        let char_pos = lower_source[..byte_pos].chars().count();
        let start = char_pos.saturating_sub(40);
        let end = (start + 140).min(chars.len());
        let mut s = String::new();
        if start > 0 {
            s.push_str("...");
        }
        s.extend(chars[start..end].iter());
        if end < chars.len() {
            s.push_str("...");
        }
        return s;
    }
    let mut s: String = chars[..140].iter().collect();
    s.push_str("...");
    s
}

fn action_csv_contains(csv: &str, target: &str) -> bool {
    csv.split(',').any(|tok| tok.trim() == target)
}

fn load_authorized_projects(
    conn: &Connection,
    actor_uid: &str,
    is_root_admin: bool,
) -> Result<HashMap<i64, String>, rusqlite::Error> {
    let mut map = HashMap::new();
    let (effective_uid, is_agent) =
        crate::authz::resolve_effective_membership_subject(conn, actor_uid)?;
    if is_root_admin && !is_agent {
        let mut stmt = conn.prepare("SELECT id FROM projects WHERE status != 'deleted'")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        for r in rows {
            map.insert(r?, "admin".to_string());
        }
        return Ok(map);
    }
    let mut stmt = conn.prepare(
        "SELECT pm.project_id, pm.role, pm.subject_kind, pm.explicit_deny_actions, pm.granted_actions
         FROM project_memberships pm
         JOIN projects p ON p.id = pm.project_id
         WHERE pm.subject_uid = ?1 AND p.status != 'deleted'",
    )?;
    let rows = stmt.query_map(params![effective_uid], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    for r in rows {
        let (pid, role, subject_kind, explicit_deny_actions, granted_actions) = r?;
        if subject_kind == "agent" || is_agent {
            if !crate::authz::agent_membership_allows_project_view(
                &role,
                &explicit_deny_actions,
                &granted_actions,
            ) {
                continue;
            }
        } else if action_csv_contains(&explicit_deny_actions, "view_project") {
            continue;
        }
        map.insert(pid, role);
    }
    Ok(map)
}

#[allow(clippy::too_many_arguments)]
fn verify_live_resource(
    conn: &Connection,
    actor_uid: &str,
    is_root_admin: bool,
    project_role: &str,
    resource_type: &str,
    resource_uid: &str,
    parent_uid: &str,
    location_anchor: &str,
    indexed_title: &str,
    indexed_body: &str,
    indexed_version: i64,
) -> Result<Option<(String, String, i64)>, rusqlite::Error> {
    match resource_type {
        "project" => {
            let row: Option<(String,)> = conn
                .query_row(
                    "SELECT name FROM projects WHERE project_uid = ?1 AND status != 'deleted'",
                    params![resource_uid],
                    |r| Ok((r.get(0)?,)),
                )
                .optional()?;
            Ok(row.map(|(name,)| (name, indexed_body.to_string(), indexed_version)))
        }
        "task" => {
            let row: Option<(String, String, String, String, i64)> = conn
                .query_row(
                    "SELECT title, description, blocked_reason, blocked_next_step, version
                     FROM tasks
                     WHERE task_uid = ?1 AND deleted_at_ms IS NULL",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            Ok(row.map(|(t, desc, br, bn, v)| {
                let body = [desc, br, bn]
                    .into_iter()
                    .filter(|s| !s.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                (t, body, v)
            }))
        }
        "comment" => {
            let row: Option<(String, String, String)> = conn
                .query_row(
                    "SELECT body, resource_type, resource_uid
                     FROM comments
                     WHERE comment_uid = ?1 AND deleted_at_ms IS NULL",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((body, parent_rtype, parent_ruid)) = row else {
                return Ok(None);
            };
            let parent_alive: bool = match parent_rtype.as_str() {
                "task" => conn
                    .query_row(
                        "SELECT 1 FROM tasks WHERE task_uid = ?1 AND deleted_at_ms IS NULL",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                "doc" | "document" => conn
                    .query_row(
                        "SELECT 1 FROM doc_documents WHERE doc_uid = ?1 AND deleted_at_ms IS NULL",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                "record" | "table_record" | "tbl_record" => conn
                    .query_row(
                        "SELECT 1 FROM tbl_records r
                         JOIN tbl_tables t ON t.id = r.table_id
                         WHERE r.record_uid = ?1 AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                "table" | "tbl_table" => conn
                    .query_row(
                        "SELECT 1 FROM tbl_tables WHERE table_uid = ?1 AND deleted_at_ms IS NULL",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                "file" => conn
                    .query_row(
                        "SELECT 1 FROM files WHERE file_uid = ?1 AND deleted_at_ms IS NULL",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                "workbook" => conn
                    .query_row(
                        "SELECT 1 FROM wb_workbooks WHERE workbook_uid = ?1 AND deleted_at_ms IS NULL",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                "project" => conn
                    .query_row(
                        "SELECT 1 FROM projects WHERE project_uid = ?1 AND status != 'deleted'",
                        params![parent_ruid],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .is_some(),
                _ => true,
            };
            if !parent_alive {
                return Ok(None);
            }
            Ok(Some((indexed_title.to_string(), body, indexed_version)))
        }
        "doc" => {
            let row: Option<(i64, String, i64, String)> = conn
                .query_row(
                    "SELECT id, title, current_version, plain_text
                     FROM doc_documents
                     WHERE doc_uid = ?1 AND deleted_at_ms IS NULL",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((doc_id, title, ver, doc_plain_text)) = row else {
                return Ok(None);
            };
            if let Some(block_uid) = location_anchor.strip_prefix("block:") {
                let block_text: Option<String> = conn
                    .query_row(
                        "SELECT plain_text
                         FROM doc_blocks
                         WHERE doc_id = ?1 AND block_uid = ?2 AND deleted_at_version IS NULL",
                        params![doc_id, block_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(live_block_text) = block_text else {
                    return Ok(None);
                };
                return Ok(Some((title, live_block_text, ver)));
            }
            Ok(Some((title, doc_plain_text, ver)))
        }
        "table" => {
            let row: Option<(String, String, i64)> = conn
                .query_row(
                    "SELECT name, description, schema_version FROM tbl_tables WHERE table_uid = ?1 AND deleted_at_ms IS NULL",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(row)
        }
        "record" => {
            // Re-evaluate live non-sensitive fields so a field upgraded to sensitive is NEVER exposed
            // even before FTS5 index rebuild/sync runs!
            let row: Option<(i64, String, i64)> = conn
                .query_row(
                    "SELECT r.table_id, r.values_json, r.version
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE r.record_uid = ?1 AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((table_id, values_json, version)) = row else {
                return Ok(None);
            };
            let (title, body) = extract_authorized_record_text(conn, table_id, &values_json)?;
            Ok(Some((title, body, version)))
        }
        "workbook" => {
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT name, current_version FROM wb_workbooks WHERE workbook_uid = ?1 AND deleted_at_ms IS NULL",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            // If parent_uid is a sheet_uid, ensure sheet is still visible
            if !parent_uid.is_empty() {
                let hidden: Option<i64> = conn
                    .query_row(
                        "SELECT hidden FROM wb_sheets WHERE sheet_uid = ?1",
                        params![parent_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if hidden != Some(0) {
                    return Ok(None);
                }
            }
            Ok(row.map(|(n, v)| (n, indexed_body.to_string(), v)))
        }
        "file" => {
            let row: Option<(String, i64, String, String, String, String)> = conn
                .query_row(
                    "SELECT f.name, f.current_version, f.created_by_uid,
                            fv.original_name, fv.storage_status, fv.parse_status
                     FROM files f
                     JOIN file_versions fv ON fv.version_uid = f.current_version_uid
                     WHERE f.file_uid = ?1 AND f.deleted_at_ms IS NULL",
                    params![resource_uid],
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
                )
                .optional()?;
            let Some((name, ver, created_by_uid, orig_name, storage_status, parse_status)) = row
            else {
                return Ok(None);
            };
            // Check file_access_policies preview_access & sharing_suspended in real time
            let policy: Option<(String, i64)> = conn
                .query_row(
                    "SELECT preview_access, sharing_suspended FROM file_access_policies WHERE file_uid = ?1",
                    params![resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((sc, suspended)) = policy {
                let is_admin =
                    is_root_admin || matches!(project_role, "project_admin" | "admin" | "owner");
                if suspended != 0 && !is_admin {
                    return Ok(None);
                }
                let allowed = match sc.as_str() {
                    "project_members" => true,
                    "uploader_and_admin" => is_admin || actor_uid == created_by_uid,
                    "restricted" => is_admin,
                    _ => is_admin || actor_uid == created_by_uid,
                };
                if !allowed {
                    return Ok(None);
                }
            }
            if storage_status != "stored" {
                return Ok(None);
            }
            if parse_status == "encrypted" {
                let safe_body = if orig_name != name {
                    orig_name
                } else {
                    String::new()
                };
                return Ok(Some((name, safe_body, ver)));
            }
            Ok(Some((name, indexed_body.to_string(), ver)))
        }
        _ => Ok(None),
    }
}

fn is_field_sensitive(config_json: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(config_json) else {
        return false;
    };
    if v.get("sensitive_policy")
        .and_then(|sp| sp.get("enabled"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    if v.get("sensitivity")
        .and_then(|s| s.get("sensitive"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    v.get("sensitive")
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
}

fn extract_authorized_record_text(
    conn: &Connection,
    table_id: i64,
    values_json: &str,
) -> Result<(String, String), rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT field_uid, name, is_primary, config_json
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let fields: Vec<(String, String, bool, bool)> = stmt
        .query_map(params![table_id], |r| {
            let fuid: String = r.get(0)?;
            let name: String = r.get(1)?;
            let is_primary: i64 = r.get(2)?;
            let cfg: String = r.get(3)?;
            Ok((fuid, name, is_primary != 0, is_field_sensitive(&cfg)))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let values_map = serde_json::from_str::<serde_json::Value>(values_json)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let mut title = String::new();
    let mut parts: Vec<String> = Vec::new();
    for (fuid, _fname, is_primary, sensitive) in fields {
        if sensitive {
            continue;
        }
        let Some(val) = values_map.get(&fuid) else {
            continue;
        };
        let rendered = value_to_index_text(val);
        if rendered.is_empty() {
            continue;
        }
        if is_primary && title.is_empty() {
            title = rendered.clone();
        }
        parts.push(rendered);
    }
    if title.is_empty()
        && let Some(first) = parts.first()
    {
        title = first.clone();
    }
    Ok((title, parts.join(" ")))
}

fn value_to_index_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        serde_json::Value::Array(arr) => arr
            .iter()
            .map(value_to_index_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        serde_json::Value::Object(obj) => obj
            .values()
            .map(value_to_index_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn collect_all_index_items(
    conn: &Connection,
    file_root_dir: &Path,
) -> Result<Vec<IndexItemInput>, rusqlite::Error> {
    let mut items: Vec<IndexItemInput> = Vec::new();

    // 1. Projects
    let mut project_uids: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.project_uid, p.name, p.created_at_ms, COALESCE(u.user_uid, '')
             FROM projects p
             LEFT JOIN users u ON u.id = p.created_by_user_id
             WHERE p.status != 'deleted'",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        for r in rows {
            let (pid, puid, name, created_at_ms, author_uid) = r?;
            project_uids.insert(pid, puid.clone());
            items.push(IndexItemInput {
                item_key: format!("project:{}", puid),
                resource_type: "project".to_string(),
                resource_uid: puid.clone(),
                parent_uid: String::new(),
                project_id: pid,
                project_uid: puid.clone(),
                content_version: 1,
                location_anchor: format!("project:{}", puid),
                title_raw: name,
                body_raw: puid,
                author_uid,
                updated_at_ms: created_at_ms,
            });
        }
    }

    // 2. Tasks
    {
        let mut stmt = conn.prepare(
            "SELECT task_uid, project_id, title, description, blocked_reason, blocked_next_step,
                    version, COALESCE(assignee_uid, updated_by_uid), updated_at_ms
             FROM tasks
             WHERE deleted_at_ms IS NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })?;
        for r in rows {
            let (tuid, pid, title, desc, br, bn, ver, author, updated_at_ms) = r?;
            let Some(puid) = project_uids.get(&pid) else {
                continue;
            };
            let body = [desc, br, bn]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            items.push(IndexItemInput {
                item_key: format!("task:{}", tuid),
                resource_type: "task".to_string(),
                resource_uid: tuid.clone(),
                parent_uid: String::new(),
                project_id: pid,
                project_uid: puid.clone(),
                content_version: ver,
                location_anchor: format!("task:{}", tuid),
                title_raw: title,
                body_raw: body,
                author_uid: author,
                updated_at_ms,
            });
        }
    }

    // 3. Comments
    {
        let mut stmt = conn.prepare(
            "SELECT comment_uid, project_id, resource_type, resource_uid, anchor_ref, anchor_quote,
                    body, author_uid, edited_at_ms, updated_at_ms
             FROM comments
             WHERE deleted_at_ms IS NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<i64>>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })?;
        for r in rows {
            let (cuid, pid, rtype, ruid, anchor_ref, quote, body, author, edited, updated) = r?;
            let Some(puid) = project_uids.get(&pid) else {
                continue;
            };
            let anchor = match anchor_ref {
                Some(ar) if !ar.is_empty() => format!("comment:{}#{}", cuid, ar),
                _ => format!("comment:{}", cuid),
            };
            let title = if !quote.trim().is_empty() {
                quote
            } else {
                format!("{}:{}", rtype, ruid)
            };
            items.push(IndexItemInput {
                item_key: format!("comment:{}", cuid),
                resource_type: "comment".to_string(),
                resource_uid: cuid,
                parent_uid: ruid,
                project_id: pid,
                project_uid: puid.clone(),
                content_version: if edited.is_some() { 2 } else { 1 },
                location_anchor: anchor,
                title_raw: title,
                body_raw: body,
                author_uid: author,
                updated_at_ms: updated,
            });
        }
    }

    // 4. Documents & active blocks (paragraph-level location anchor)
    {
        let mut stmt = conn.prepare(
            "SELECT id, doc_uid, project_id, title, current_version, plain_text, updated_by_uid, updated_at_ms
             FROM doc_documents
             WHERE deleted_at_ms IS NULL",
        )?;
        type DocRow = (i64, String, i64, String, i64, String, String, i64);
        let docs: Vec<DocRow> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut block_stmt = conn.prepare(
            "SELECT block_uid, plain_text
             FROM doc_blocks
             WHERE doc_id = ?1 AND deleted_at_version IS NULL
             ORDER BY position ASC, id ASC",
        )?;

        for (doc_id, doc_uid, pid, title, ver, plain_text, author, updated) in docs {
            let Some(puid) = project_uids.get(&pid) else {
                continue;
            };
            let blocks: Vec<(String, String)> = block_stmt
                .query_map(params![doc_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            if blocks.is_empty() {
                items.push(IndexItemInput {
                    item_key: format!("doc:{}:root", doc_uid),
                    resource_type: "doc".to_string(),
                    resource_uid: doc_uid.clone(),
                    parent_uid: doc_uid.clone(),
                    project_id: pid,
                    project_uid: puid.clone(),
                    content_version: ver,
                    location_anchor: format!("doc:{}", doc_uid),
                    title_raw: title,
                    body_raw: plain_text,
                    author_uid: author,
                    updated_at_ms: updated,
                });
            } else {
                // Index each block so search hits pinpoint exact block_uid paragraph
                for (block_uid, btext) in blocks {
                    items.push(IndexItemInput {
                        item_key: format!("doc:{}:{}", doc_uid, block_uid),
                        resource_type: "doc".to_string(),
                        resource_uid: doc_uid.clone(),
                        parent_uid: doc_uid.clone(),
                        project_id: pid,
                        project_uid: puid.clone(),
                        content_version: ver,
                        location_anchor: format!("block:{}", block_uid),
                        title_raw: title.clone(),
                        body_raw: btext,
                        author_uid: author.clone(),
                        updated_at_ms: updated,
                    });
                }
            }
        }
    }

    // 5. Structured Tables & Authorized Records (excluding sensitive fields)
    {
        let mut stmt = conn.prepare(
            "SELECT id, table_uid, project_id, name, description, schema_version, updated_by_uid, updated_at_ms
             FROM tbl_tables
             WHERE deleted_at_ms IS NULL",
        )?;
        type TableRow = (i64, String, i64, String, String, i64, String, i64);
        let tables: Vec<TableRow> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut rec_stmt = conn.prepare(
            "SELECT record_uid, version, values_json, updated_by_uid, updated_at_ms
             FROM tbl_records
             WHERE table_id = ?1 AND deleted_at_ms IS NULL",
        )?;

        for (table_id, table_uid, pid, name, desc, schema_ver, author, updated) in tables {
            let Some(puid) = project_uids.get(&pid) else {
                continue;
            };
            items.push(IndexItemInput {
                item_key: format!("table:{}", table_uid),
                resource_type: "table".to_string(),
                resource_uid: table_uid.clone(),
                parent_uid: String::new(),
                project_id: pid,
                project_uid: puid.clone(),
                content_version: schema_ver,
                location_anchor: format!("table:{}", table_uid),
                title_raw: name,
                body_raw: desc,
                author_uid: author,
                updated_at_ms: updated,
            });

            let recs: Vec<(String, i64, String, String, i64)> = rec_stmt
                .query_map(params![table_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;

            for (record_uid, ver, values_json, rec_author, rec_updated) in recs {
                let (title, body) = extract_authorized_record_text(conn, table_id, &values_json)?;
                items.push(IndexItemInput {
                    item_key: format!("record:{}:{}", table_uid, record_uid),
                    resource_type: "record".to_string(),
                    resource_uid: record_uid.clone(),
                    parent_uid: table_uid.clone(),
                    project_id: pid,
                    project_uid: puid.clone(),
                    content_version: ver,
                    location_anchor: format!("record:{}", record_uid),
                    title_raw: title,
                    body_raw: body,
                    author_uid: rec_author,
                    updated_at_ms: rec_updated,
                });
            }
        }
    }

    // 6. Workbooks (visible sheets & visible cell content only)
    {
        let mut stmt = conn.prepare(
            "SELECT id, workbook_uid, project_id, name, current_version, updated_by_uid, updated_at_ms
             FROM wb_workbooks
             WHERE deleted_at_ms IS NULL",
        )?;
        let wbs: Vec<(i64, String, i64, String, i64, String, i64)> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut sheet_stmt = conn.prepare(
            "SELECT sheet_uid, name
             FROM wb_sheets
             WHERE workbook_id = ?1 AND hidden = 0
             ORDER BY position ASC, id ASC",
        )?;
        let mut chunk_stmt = conn.prepare(
            "SELECT c.cells_json
             FROM wb_chunk_pointers p
             JOIN wb_chunks c ON c.id = p.chunk_id
             WHERE p.workbook_id = ?1 AND p.sheet_uid = ?2",
        )?;

        for (wb_id, wb_uid, pid, wb_name, ver, author, updated) in wbs {
            let Some(puid) = project_uids.get(&pid) else {
                continue;
            };
            let sheets: Vec<(String, String)> = sheet_stmt
                .query_map(params![wb_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;

            for (sheet_uid, sheet_name) in sheets {
                let chunks: Vec<String> = chunk_stmt
                    .query_map(params![wb_id, &sheet_uid], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut cell_texts: Vec<String> = Vec::new();
                let mut first_cell_ref: Option<String> = None;
                for cj in chunks {
                    if let Ok(serde_json::Value::Object(map)) =
                        serde_json::from_str::<serde_json::Value>(&cj)
                    {
                        for (coord, cell_val) in map {
                            if first_cell_ref.is_none() {
                                first_cell_ref = Some(format_chunk_coord(&coord));
                            }
                            if let Some(obj) = cell_val.as_object() {
                                if let Some(s) = obj
                                    .get("display")
                                    .or_else(|| obj.get("raw"))
                                    .or_else(|| obj.get("input"))
                                    .and_then(|v| v.as_str())
                                {
                                    if !s.trim().is_empty() {
                                        cell_texts.push(s.to_string());
                                    }
                                } else if let Some(v) = obj.get("value") {
                                    let t = value_to_index_text(v);
                                    if !t.trim().is_empty() {
                                        cell_texts.push(t);
                                    }
                                }
                            }
                        }
                    }
                }
                let anchor_cell = first_cell_ref.unwrap_or_else(|| "A1".to_string());
                items.push(IndexItemInput {
                    item_key: format!("workbook:{}:{}", wb_uid, sheet_uid),
                    resource_type: "workbook".to_string(),
                    resource_uid: wb_uid.clone(),
                    parent_uid: sheet_uid,
                    project_id: pid,
                    project_uid: puid.clone(),
                    content_version: ver,
                    location_anchor: format!("sheet:{}!{}", sheet_name, anchor_cell),
                    title_raw: format!("{} / {}", wb_name, sheet_name),
                    body_raw: cell_texts.join(" "),
                    author_uid: author.clone(),
                    updated_at_ms: updated,
                });
            }
        }
    }

    // 7. Files (filename + extractable text from non-encrypted/non-quarantined blobs)
    {
        let mut stmt = conn.prepare(
            "SELECT f.file_uid, f.project_id, f.name, f.current_version, f.updated_by_uid, f.updated_at_ms,
                    fv.original_name, fv.detected_mime, fv.storage_status, fv.parse_status, fv.blake3_hex
             FROM files f
             JOIN file_versions fv ON fv.version_uid = f.current_version_uid
             WHERE f.deleted_at_ms IS NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
            ))
        })?;
        for r in rows {
            let (
                file_uid,
                pid,
                name,
                ver,
                author,
                updated,
                orig_name,
                mime,
                storage_status,
                parse_status,
                blake3_hex,
            ) = r?;
            let Some(puid) = project_uids.get(&pid) else {
                continue;
            };
            let extracted = if storage_status == "stored" && parse_status != "encrypted" {
                extract_file_text(file_root_dir, &blake3_hex, &name, &mime)
            } else {
                String::new()
            };
            let body = if orig_name != name {
                format!("{} {}", orig_name, extracted).trim().to_string()
            } else {
                extracted
            };
            items.push(IndexItemInput {
                item_key: format!("file:{}", file_uid),
                resource_type: "file".to_string(),
                resource_uid: file_uid.clone(),
                parent_uid: String::new(),
                project_id: pid,
                project_uid: puid.clone(),
                content_version: ver,
                location_anchor: format!("file:{}#v{}", file_uid, ver),
                title_raw: name,
                body_raw: body,
                author_uid: author,
                updated_at_ms: updated,
            });
        }
    }

    Ok(items)
}

fn format_chunk_coord(coord: &str) -> String {
    // Chunk keys are often "r,c" (0-based) or already "A1"
    if let Some((rs, cs)) = coord.split_once(',')
        && let (Ok(r), Ok(c)) = (rs.parse::<usize>(), cs.parse::<usize>())
    {
        return format!("{}{}", col_to_a1(c), r + 1);
    }
    coord.to_string()
}

fn col_to_a1(mut col: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.into_iter().rev().collect()
}

fn extract_file_text(file_root_dir: &Path, blake3_hex: &str, name: &str, mime: &str) -> String {
    let lower_name = name.to_lowercase();
    let is_text_like = mime.starts_with("text/")
        || mime == "application/json"
        || mime == "application/xml"
        || lower_name.ends_with(".txt")
        || lower_name.ends_with(".md")
        || lower_name.ends_with(".csv")
        || lower_name.ends_with(".tsv")
        || lower_name.ends_with(".json")
        || lower_name.ends_with(".xml")
        || lower_name.ends_with(".log");
    if !is_text_like || blake3_hex.len() < 4 {
        return String::new();
    }
    let blob_path = file_root_dir
        .join("blobs")
        .join(&blake3_hex[0..2])
        .join(&blake3_hex[2..4])
        .join(blake3_hex);
    let Ok(bytes) = std::fs::read(&blob_path) else {
        return String::new();
    };
    let slice = if bytes.len() > MAX_FILE_EXTRACT_BYTES {
        &bytes[..MAX_FILE_EXTRACT_BYTES]
    } else {
        &bytes[..]
    };
    String::from_utf8_lossy(slice).into_owned()
}

fn apply_incremental_sync(
    conn: &mut Connection,
    items: &[IndexItemInput],
    index_version: i64,
    now: i64,
) -> Result<i64, rusqlite::Error> {
    // Load existing keys + (content_version, title_raw, body_raw) to avoid rewriting unchanged rows
    let mut existing: HashMap<String, (i64, String, String)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT item_key, content_version, title_raw, body_raw FROM search_index_items",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for r in rows {
            let (k, v, t, b) = r?;
            existing.insert(k, (v, t, b));
        }
    }

    let mut seen: HashSet<&str> = HashSet::with_capacity(items.len());
    let tx = conn.unchecked_transaction()?;
    for item in items {
        seen.insert(item.item_key.as_str());
        let unchanged = existing
            .get(&item.item_key)
            .map(|(v, t, b)| {
                *v == item.content_version && t == &item.title_raw && b == &item.body_raw
            })
            .unwrap_or(false);
        if !unchanged {
            upsert_item(&tx, item, index_version, now)?;
        }
    }
    for old_key in existing.keys() {
        if !seen.contains(old_key.as_str()) {
            tx.execute(
                "DELETE FROM search_index_items WHERE item_key = ?1",
                params![old_key],
            )?;
        }
    }
    tx.commit()?;
    Ok(items.len() as i64)
}

fn upsert_item(
    conn: &Connection,
    item: &IndexItemInput,
    index_version: i64,
    now: i64,
) -> Result<(), rusqlite::Error> {
    let title_tokens = tokenize_for_index(&item.title_raw);
    let body_tokens = tokenize_for_index(&item.body_raw);
    conn.execute(
        "INSERT INTO search_index_items (
            item_key, resource_type, resource_uid, parent_uid, project_id, project_uid,
            content_version, location_anchor, title_raw, body_raw, title_tokens, body_tokens,
            author_uid, updated_at_ms, index_version, indexed_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
        ON CONFLICT(item_key) DO UPDATE SET
            resource_type = excluded.resource_type,
            resource_uid = excluded.resource_uid,
            parent_uid = excluded.parent_uid,
            project_id = excluded.project_id,
            project_uid = excluded.project_uid,
            content_version = excluded.content_version,
            location_anchor = excluded.location_anchor,
            title_raw = excluded.title_raw,
            body_raw = excluded.body_raw,
            title_tokens = excluded.title_tokens,
            body_tokens = excluded.body_tokens,
            author_uid = excluded.author_uid,
            updated_at_ms = excluded.updated_at_ms,
            index_version = excluded.index_version,
            indexed_at_ms = excluded.indexed_at_ms",
        params![
            item.item_key,
            item.resource_type,
            item.resource_uid,
            item.parent_uid,
            item.project_id,
            item.project_uid,
            item.content_version,
            item.location_anchor,
            item.title_raw,
            item.body_raw,
            title_tokens,
            body_tokens,
            item.author_uid,
            item.updated_at_ms,
            index_version,
            now
        ],
    )?;
    Ok(())
}

fn has_changes_since(conn: &Connection, cutoff_ms: i64) -> Result<bool, rusqlite::Error> {
    const PROBES: &[&str] = &[
        "SELECT 1 FROM tbl_records WHERE updated_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM tbl_records WHERE deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM tasks WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM doc_documents WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM comments WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM files WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM wb_workbooks WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM tbl_tables WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1 LIMIT 1",
        "SELECT 1 FROM projects WHERE updated_at_ms >= ?1 LIMIT 1",
    ];
    for sql in PROBES {
        if conn
            .query_row(sql, params![cutoff_ms], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn sync_delta_since(
    conn: &mut Connection,
    file_root_dir: &Path,
    cutoff_ms: i64,
    index_version: i64,
    now: i64,
) -> Result<i64, rusqlite::Error> {
    let mut project_uids: HashMap<i64, String> = HashMap::new();
    let mut delta_items: Vec<IndexItemInput> = Vec::new();
    let mut delete_keys: Vec<String> = Vec::new();
    let mut delete_prefixes: Vec<String> = Vec::new();
    let mut delete_project_ids: Vec<i64> = Vec::new();

    {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.project_uid, p.name, p.status, p.created_at_ms, p.updated_at_ms,
                    COALESCE(u.user_uid, '')
             FROM projects p
             LEFT JOIN users u ON u.id = p.created_by_user_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        for row in rows {
            let (pid, puid, name, status, created_at_ms, updated_at_ms, author_uid) = row?;
            if status == "deleted" {
                if updated_at_ms >= cutoff_ms {
                    delete_keys.push(format!("project:{puid}"));
                    delete_project_ids.push(pid);
                }
                continue;
            }
            project_uids.insert(pid, puid.clone());
            if updated_at_ms >= cutoff_ms {
                delta_items.push(IndexItemInput {
                    item_key: format!("project:{puid}"),
                    resource_type: "project".to_string(),
                    resource_uid: puid.clone(),
                    parent_uid: String::new(),
                    project_id: pid,
                    project_uid: puid.clone(),
                    content_version: 1,
                    location_anchor: format!("project:{puid}"),
                    title_raw: name,
                    body_raw: puid,
                    author_uid,
                    updated_at_ms: created_at_ms.max(updated_at_ms),
                });
            }
        }
    }

    // Delta tasks
    {
        struct TaskDelta {
            task_uid: String,
            project_id: i64,
            title: String,
            desc: String,
            br: String,
            bn: String,
            ver: i64,
            author: String,
            updated: i64,
            deleted: Option<i64>,
        }
        let mut stmt = conn.prepare(
            "SELECT task_uid, project_id, title, description, blocked_reason, blocked_next_step,
                    version, COALESCE(assignee_uid, updated_by_uid), updated_at_ms, deleted_at_ms
             FROM tasks
             WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1",
        )?;
        let rows: Vec<TaskDelta> = stmt
            .query_map(params![cutoff_ms], |r| {
                Ok(TaskDelta {
                    task_uid: r.get(0)?,
                    project_id: r.get(1)?,
                    title: r.get(2)?,
                    desc: r.get(3)?,
                    br: r.get(4)?,
                    bn: r.get(5)?,
                    ver: r.get(6)?,
                    author: r.get(7)?,
                    updated: r.get(8)?,
                    deleted: r.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for t in rows {
            if t.deleted.is_some() {
                delete_keys.push(format!("task:{}", t.task_uid));
                continue;
            }
            let Some(puid) = project_uids.get(&t.project_id) else {
                continue;
            };
            let body = [t.desc, t.br, t.bn]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            delta_items.push(IndexItemInput {
                item_key: format!("task:{}", t.task_uid),
                resource_type: "task".to_string(),
                resource_uid: t.task_uid.clone(),
                parent_uid: String::new(),
                project_id: t.project_id,
                project_uid: puid.clone(),
                content_version: t.ver,
                location_anchor: format!("task:{}", t.task_uid),
                title_raw: t.title,
                body_raw: body,
                author_uid: t.author,
                updated_at_ms: t.updated,
            });
        }
    }

    // Delta comments
    {
        struct CommentDelta {
            cuid: String,
            pid: i64,
            rtype: String,
            ruid: String,
            anchor_ref: Option<String>,
            quote: String,
            body: String,
            author: String,
            edited: Option<i64>,
            updated: i64,
            deleted: Option<i64>,
        }
        let mut stmt = conn.prepare(
            "SELECT comment_uid, project_id, resource_type, resource_uid, anchor_ref, anchor_quote,
                    body, author_uid, edited_at_ms, updated_at_ms, deleted_at_ms
             FROM comments
             WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1",
        )?;
        let rows: Vec<CommentDelta> = stmt
            .query_map(params![cutoff_ms], |r| {
                Ok(CommentDelta {
                    cuid: r.get(0)?,
                    pid: r.get(1)?,
                    rtype: r.get(2)?,
                    ruid: r.get(3)?,
                    anchor_ref: r.get(4)?,
                    quote: r.get(5)?,
                    body: r.get(6)?,
                    author: r.get(7)?,
                    edited: r.get(8)?,
                    updated: r.get(9)?,
                    deleted: r.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for c in rows {
            if c.deleted.is_some() {
                delete_keys.push(format!("comment:{}", c.cuid));
                continue;
            }
            let Some(puid) = project_uids.get(&c.pid) else {
                continue;
            };
            let anchor = match c.anchor_ref {
                Some(ar) if !ar.is_empty() => format!("comment:{}#{}", c.cuid, ar),
                _ => format!("comment:{}", c.cuid),
            };
            let title = if !c.quote.trim().is_empty() {
                c.quote
            } else {
                format!("{}:{}", c.rtype, c.ruid)
            };
            delta_items.push(IndexItemInput {
                item_key: format!("comment:{}", c.cuid),
                resource_type: "comment".to_string(),
                resource_uid: c.cuid,
                parent_uid: c.ruid,
                project_id: c.pid,
                project_uid: puid.clone(),
                content_version: if c.edited.is_some() { 2 } else { 1 },
                location_anchor: anchor,
                title_raw: title,
                body_raw: c.body,
                author_uid: c.author,
                updated_at_ms: c.updated,
            });
        }
    }

    // Delta documents & active blocks
    {
        struct DocDelta {
            doc_id: i64,
            doc_uid: String,
            pid: i64,
            title: String,
            ver: i64,
            plain_text: String,
            author: String,
            updated: i64,
            deleted: Option<i64>,
        }
        let mut stmt = conn.prepare(
            "SELECT id, doc_uid, project_id, title, current_version, plain_text,
                    updated_by_uid, updated_at_ms, deleted_at_ms
             FROM doc_documents
             WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1",
        )?;
        let docs: Vec<DocDelta> = stmt
            .query_map(params![cutoff_ms], |r| {
                Ok(DocDelta {
                    doc_id: r.get(0)?,
                    doc_uid: r.get(1)?,
                    pid: r.get(2)?,
                    title: r.get(3)?,
                    ver: r.get(4)?,
                    plain_text: r.get(5)?,
                    author: r.get(6)?,
                    updated: r.get(7)?,
                    deleted: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut block_stmt = conn.prepare(
            "SELECT block_uid, plain_text
             FROM doc_blocks
             WHERE doc_id = ?1 AND deleted_at_version IS NULL
             ORDER BY position ASC, id ASC",
        )?;
        for d in docs {
            delete_prefixes.push(format!("doc:{}:%", d.doc_uid));
            if d.deleted.is_some() {
                continue;
            }
            let Some(puid) = project_uids.get(&d.pid) else {
                continue;
            };
            let blocks: Vec<(String, String)> = block_stmt
                .query_map(params![d.doc_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            if blocks.is_empty() {
                delta_items.push(IndexItemInput {
                    item_key: format!("doc:{}:root", d.doc_uid),
                    resource_type: "doc".to_string(),
                    resource_uid: d.doc_uid.clone(),
                    parent_uid: d.doc_uid.clone(),
                    project_id: d.pid,
                    project_uid: puid.clone(),
                    content_version: d.ver,
                    location_anchor: format!("doc:{}", d.doc_uid),
                    title_raw: d.title,
                    body_raw: d.plain_text,
                    author_uid: d.author,
                    updated_at_ms: d.updated,
                });
            } else {
                for (block_uid, btext) in blocks {
                    delta_items.push(IndexItemInput {
                        item_key: format!("doc:{}:{}", d.doc_uid, block_uid),
                        resource_type: "doc".to_string(),
                        resource_uid: d.doc_uid.clone(),
                        parent_uid: d.doc_uid.clone(),
                        project_id: d.pid,
                        project_uid: puid.clone(),
                        content_version: d.ver,
                        location_anchor: format!("block:{block_uid}"),
                        title_raw: d.title.clone(),
                        body_raw: btext,
                        author_uid: d.author.clone(),
                        updated_at_ms: d.updated,
                    });
                }
            }
        }
    }

    // Delta tables & records (O(changed_records) via idx_tbl_records_updated / idx_tbl_records_deleted)
    {
        struct TableMetaRow {
            table_id: i64,
            table_uid: String,
            pid: i64,
            name: String,
            desc: String,
            schema_ver: i64,
            author: String,
            updated: i64,
            deleted: Option<i64>,
        }
        let mut table_map: HashMap<i64, (String, i64)> = HashMap::new();
        let mut tstmt = conn.prepare(
            "SELECT id, table_uid, project_id, name, description, schema_version,
                    updated_by_uid, updated_at_ms, deleted_at_ms
             FROM tbl_tables",
        )?;
        let tables: Vec<TableMetaRow> = tstmt
            .query_map([], |r| {
                Ok(TableMetaRow {
                    table_id: r.get(0)?,
                    table_uid: r.get(1)?,
                    pid: r.get(2)?,
                    name: r.get(3)?,
                    desc: r.get(4)?,
                    schema_ver: r.get(5)?,
                    author: r.get(6)?,
                    updated: r.get(7)?,
                    deleted: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for t in tables {
            if let Some(del_ms) = t.deleted {
                if t.updated >= cutoff_ms || del_ms >= cutoff_ms {
                    delete_keys.push(format!("table:{}", t.table_uid));
                    delete_prefixes.push(format!("record:{}:%", t.table_uid));
                }
                continue;
            }
            table_map.insert(t.table_id, (t.table_uid.clone(), t.pid));
            if t.updated >= cutoff_ms
                && let Some(puid) = project_uids.get(&t.pid)
            {
                delta_items.push(IndexItemInput {
                    item_key: format!("table:{}", t.table_uid),
                    resource_type: "table".to_string(),
                    resource_uid: t.table_uid.clone(),
                    parent_uid: String::new(),
                    project_id: t.pid,
                    project_uid: puid.clone(),
                    content_version: t.schema_ver,
                    location_anchor: format!("table:{}", t.table_uid),
                    title_raw: t.name,
                    body_raw: t.desc,
                    author_uid: t.author,
                    updated_at_ms: t.updated,
                });
            }
        }

        struct RecDelta {
            table_id: i64,
            record_uid: String,
            ver: i64,
            values_json: String,
            author: String,
            updated: i64,
            deleted: Option<i64>,
        }
        let mut rstmt = conn.prepare(
            "SELECT table_id, record_uid, version, values_json, updated_by_uid, updated_at_ms, deleted_at_ms
             FROM tbl_records
             WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1",
        )?;
        let recs: Vec<RecDelta> = rstmt
            .query_map(params![cutoff_ms], |r| {
                Ok(RecDelta {
                    table_id: r.get(0)?,
                    record_uid: r.get(1)?,
                    ver: r.get(2)?,
                    values_json: r.get(3)?,
                    author: r.get(4)?,
                    updated: r.get(5)?,
                    deleted: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for rec in recs {
            let Some((tuid, pid)) = table_map.get(&rec.table_id) else {
                continue;
            };
            if rec.deleted.is_some() {
                delete_keys.push(format!("record:{tuid}:{}", rec.record_uid));
                continue;
            }
            let Some(puid) = project_uids.get(pid) else {
                continue;
            };
            let (title, body) =
                extract_authorized_record_text(conn, rec.table_id, &rec.values_json)?;
            delta_items.push(IndexItemInput {
                item_key: format!("record:{tuid}:{}", rec.record_uid),
                resource_type: "record".to_string(),
                resource_uid: rec.record_uid.clone(),
                parent_uid: tuid.clone(),
                project_id: *pid,
                project_uid: puid.clone(),
                content_version: rec.ver,
                location_anchor: format!("record:{}", rec.record_uid),
                title_raw: title,
                body_raw: body,
                author_uid: rec.author,
                updated_at_ms: rec.updated,
            });
        }
    }

    // Delta workbooks (visible sheets & visible cell content only, parity with collect_all_index_items)
    {
        struct WbDelta {
            wb_id: i64,
            wb_uid: String,
            pid: i64,
            name: String,
            ver: i64,
            author: String,
            updated: i64,
            deleted: Option<i64>,
        }
        let mut wstmt = conn.prepare(
            "SELECT id, workbook_uid, project_id, name, current_version,
                    updated_by_uid, updated_at_ms, deleted_at_ms
             FROM wb_workbooks
             WHERE updated_at_ms >= ?1 OR deleted_at_ms >= ?1",
        )?;
        let wbs: Vec<WbDelta> = wstmt
            .query_map(params![cutoff_ms], |r| {
                Ok(WbDelta {
                    wb_id: r.get(0)?,
                    wb_uid: r.get(1)?,
                    pid: r.get(2)?,
                    name: r.get(3)?,
                    ver: r.get(4)?,
                    author: r.get(5)?,
                    updated: r.get(6)?,
                    deleted: r.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut sheet_stmt = conn.prepare(
            "SELECT sheet_uid, name
             FROM wb_sheets
             WHERE workbook_id = ?1 AND hidden = 0
             ORDER BY position ASC, id ASC",
        )?;
        let mut chunk_stmt = conn.prepare(
            "SELECT c.cells_json
             FROM wb_chunk_pointers p
             JOIN wb_chunks c ON c.id = p.chunk_id
             WHERE p.workbook_id = ?1 AND p.sheet_uid = ?2",
        )?;
        for wb in wbs {
            delete_prefixes.push(format!("workbook:{}:%", wb.wb_uid));
            if wb.deleted.is_some() {
                continue;
            }
            let Some(puid) = project_uids.get(&wb.pid) else {
                continue;
            };
            let sheets: Vec<(String, String)> = sheet_stmt
                .query_map(params![wb.wb_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            for (sheet_uid, sheet_name) in sheets {
                let chunks: Vec<String> = chunk_stmt
                    .query_map(params![wb.wb_id, &sheet_uid], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut cell_texts: Vec<String> = Vec::new();
                let mut first_cell_ref: Option<String> = None;
                for cj in chunks {
                    if let Ok(serde_json::Value::Object(map)) =
                        serde_json::from_str::<serde_json::Value>(&cj)
                    {
                        for (coord, cell_val) in map {
                            if first_cell_ref.is_none() {
                                first_cell_ref = Some(format_chunk_coord(&coord));
                            }
                            if let Some(obj) = cell_val.as_object() {
                                if let Some(s) = obj
                                    .get("display")
                                    .or_else(|| obj.get("raw"))
                                    .or_else(|| obj.get("input"))
                                    .and_then(|v| v.as_str())
                                {
                                    if !s.trim().is_empty() {
                                        cell_texts.push(s.to_string());
                                    }
                                } else if let Some(v) = obj.get("value") {
                                    let t = value_to_index_text(v);
                                    if !t.trim().is_empty() {
                                        cell_texts.push(t);
                                    }
                                }
                            }
                        }
                    }
                }
                let anchor_cell = first_cell_ref.unwrap_or_else(|| "A1".to_string());
                delta_items.push(IndexItemInput {
                    item_key: format!("workbook:{}:{}", wb.wb_uid, sheet_uid),
                    resource_type: "workbook".to_string(),
                    resource_uid: wb.wb_uid.clone(),
                    parent_uid: sheet_uid,
                    project_id: wb.pid,
                    project_uid: puid.clone(),
                    content_version: wb.ver,
                    location_anchor: format!("sheet:{}!{}", sheet_name, anchor_cell),
                    title_raw: format!("{} / {}", wb.name, sheet_name),
                    body_raw: cell_texts.join(" "),
                    author_uid: wb.author.clone(),
                    updated_at_ms: wb.updated,
                });
            }
        }
    }

    // Delta files
    {
        struct FileDelta {
            file_uid: String,
            pid: i64,
            name: String,
            ver: i64,
            author: String,
            updated: i64,
            deleted: Option<i64>,
            orig_name: String,
            mime: String,
            storage_status: String,
            parse_status: String,
            blake3_hex: String,
        }
        let mut fstmt = conn.prepare(
            "SELECT f.file_uid, f.project_id, f.name, f.current_version, f.updated_by_uid,
                    f.updated_at_ms, f.deleted_at_ms,
                    COALESCE(fv.original_name, f.name), COALESCE(fv.detected_mime, ''),
                    COALESCE(fv.storage_status, ''), COALESCE(fv.parse_status, ''),
                    COALESCE(fv.blake3_hex, '')
             FROM files f
             LEFT JOIN file_versions fv ON fv.version_uid = f.current_version_uid
             WHERE f.updated_at_ms >= ?1 OR f.deleted_at_ms >= ?1",
        )?;
        let files: Vec<FileDelta> = fstmt
            .query_map(params![cutoff_ms], |r| {
                Ok(FileDelta {
                    file_uid: r.get(0)?,
                    pid: r.get(1)?,
                    name: r.get(2)?,
                    ver: r.get(3)?,
                    author: r.get(4)?,
                    updated: r.get(5)?,
                    deleted: r.get(6)?,
                    orig_name: r.get(7)?,
                    mime: r.get(8)?,
                    storage_status: r.get(9)?,
                    parse_status: r.get(10)?,
                    blake3_hex: r.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for f in files {
            if f.deleted.is_some() {
                delete_keys.push(format!("file:{}", f.file_uid));
                continue;
            }
            let Some(puid) = project_uids.get(&f.pid) else {
                continue;
            };
            let extracted = if f.storage_status == "stored" && f.parse_status != "encrypted" {
                extract_file_text(file_root_dir, &f.blake3_hex, &f.name, &f.mime)
            } else {
                String::new()
            };
            let body = if f.orig_name != f.name {
                format!("{} {}", f.orig_name, extracted).trim().to_string()
            } else {
                extracted
            };
            delta_items.push(IndexItemInput {
                item_key: format!("file:{}", f.file_uid),
                resource_type: "file".to_string(),
                resource_uid: f.file_uid.clone(),
                parent_uid: String::new(),
                project_id: f.pid,
                project_uid: puid.clone(),
                content_version: f.ver,
                location_anchor: format!("file:{}#v{}", f.file_uid, f.ver),
                title_raw: f.name,
                body_raw: body,
                author_uid: f.author,
                updated_at_ms: f.updated,
            });
        }
    }

    let touched =
        (delta_items.len() + delete_keys.len() + delete_prefixes.len() + delete_project_ids.len())
            as i64;
    if touched == 0 {
        return Ok(0);
    }

    let tx = conn.unchecked_transaction()?;
    for pid in &delete_project_ids {
        tx.execute(
            "DELETE FROM search_index_items WHERE project_id = ?1",
            params![pid],
        )?;
    }
    for pat in &delete_prefixes {
        tx.execute(
            "DELETE FROM search_index_items WHERE item_key LIKE ?1",
            params![pat],
        )?;
    }
    for key in &delete_keys {
        tx.execute(
            "DELETE FROM search_index_items WHERE item_key = ?1",
            params![key],
        )?;
    }
    for item in &delta_items {
        upsert_item(&tx, item, index_version, now)?;
    }
    tx.commit()?;
    Ok(touched)
}
