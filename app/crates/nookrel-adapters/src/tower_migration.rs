use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::credentials::{CredentialError, CredentialService, MasterKeyRing};
use crate::db::{DbError, DbPool};
use crate::file_store::{ChecksumManifest, FileStore};
use crate::observability::redact_secrets;

pub const READ_ONLY_TOWER_SCOPES: &[&str] = &[
    "projects:read",
    "tasks:read",
    "lists:read",
    "docs:read",
    "members:read",
    "comments:read",
    "attachments:read",
    "tables:read",
];

#[derive(Debug, Error)]
pub enum TowerMigrationError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("connection revoked: {0}")]
    ConnectionRevoked(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("upstream error: {0}")]
    Upstream(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerScopePreview {
    pub read_only: bool,
    pub zero_source_write_guarantee: bool,
    pub declared_scopes: Vec<String>,
    pub supported_channels: Vec<String>,
    pub excluded_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTowerConnectionInput {
    pub name: String,
    pub base_url: String,
    pub access_token: String,
    #[serde(default)]
    pub requested_scopes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerConnectionSummary {
    pub connection_uid: String,
    pub name: String,
    pub base_url: String,
    pub declared_scopes: Vec<String>,
    pub status: String,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceMember {
    pub source_id: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    /// Any password/secret field in source export is strictly ignored and stripped!
    #[serde(default)]
    pub password_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceProject {
    pub source_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author_source_id: String,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceList {
    pub source_id: String,
    pub project_source_id: String,
    pub name: String,
    #[serde(default)]
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceTask {
    pub source_id: String,
    pub project_source_id: String,
    #[serde(default)]
    pub list_source_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub author_source_id: String,
    #[serde(default)]
    pub assignee_source_id: Option<String>,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceDoc {
    pub source_id: String,
    pub project_source_id: String,
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub author_source_id: String,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceComment {
    pub source_id: String,
    pub project_source_id: String,
    pub target_type: String,
    pub target_source_id: String,
    pub body: String,
    #[serde(default)]
    pub author_source_id: String,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceAttachment {
    pub source_id: String,
    pub project_source_id: String,
    pub file_name: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub sha256_hex: String,
    #[serde(default)]
    pub content_utf8: Option<String>,
    #[serde(default)]
    pub accessible: bool,
    #[serde(default)]
    pub inaccessible_reason: Option<String>,
    #[serde(default)]
    pub author_source_id: String,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerSourceTable {
    pub source_id: String,
    pub project_source_id: String,
    pub name: String,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub rows: Vec<HashMap<String, String>>,
    #[serde(default)]
    pub author_source_id: String,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerCategoryRestriction {
    pub restricted_count: usize,
    pub readable: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Complete Tower export/fetch bundle (used by both read-only Mock/API fetch and local file channel).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerExportBundle {
    #[serde(default)]
    pub projects: Vec<TowerSourceProject>,
    #[serde(default)]
    pub lists: Vec<TowerSourceList>,
    #[serde(default)]
    pub tasks: Vec<TowerSourceTask>,
    #[serde(default)]
    pub docs: Vec<TowerSourceDoc>,
    #[serde(default)]
    pub members: Vec<TowerSourceMember>,
    #[serde(default)]
    pub comments: Vec<TowerSourceComment>,
    #[serde(default)]
    pub attachments: Vec<TowerSourceAttachment>,
    #[serde(default)]
    pub tables: Vec<TowerSourceTable>,
    /// Optional per-category restriction metadata reported by source API or export manifest.
    #[serde(default)]
    pub category_restrictions: HashMap<String, TowerCategoryRestriction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryInventoryReport {
    pub category: String,
    pub readable: bool,
    pub count: usize,
    pub restricted_count: usize,
    pub inaccessible_reason: Option<String>,
    pub requires_local_supplement: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerInventoryReport {
    pub batch_uid: String,
    pub channel: String,
    pub connection_uid: Option<String>,
    pub complete_migration_possible: bool,
    pub categories: Vec<CategoryInventoryReport>,
    pub missing_categories: Vec<String>,
    pub generated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerDryRunInput {
    #[serde(default)]
    pub selected_project_source_ids: Vec<String>,
    #[serde(default)]
    pub member_mappings: HashMap<String, String>,
    #[serde(default)]
    pub conflict_strategy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberMappingPreview {
    pub source_id: String,
    pub display_name: String,
    pub email: Option<String>,
    pub duplicate_display_name: bool,
    pub mapped_target_uid: Option<String>,
    pub status: String,
    pub requires_disambiguation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentCheckItem {
    pub source_id: String,
    pub project_source_id: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub accessible: bool,
    pub checksum_valid: bool,
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictPreviewItem {
    pub source_type: String,
    pub source_id: String,
    pub name_or_title: String,
    pub conflict_kind: String,
    pub existing_target_uid: String,
    pub planned_action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingManifestItem {
    pub category: String,
    pub source_id: Option<String>,
    pub label: String,
    pub reason: String,
    pub requires_local_supplement: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryDryRunSummary {
    pub category: String,
    pub readable: bool,
    pub source_count: usize,
    pub will_write_count: usize,
    pub conflict_count: usize,
    pub skipped_count: usize,
    pub missing_or_restricted_count: usize,
    pub requires_local_supplement: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerDryRunReport {
    pub batch_uid: String,
    pub dry_run_hash: String,
    pub conflict_strategy: String,
    pub selected_project_source_ids: Vec<String>,
    pub can_commit: bool,
    pub blocking_reasons: Vec<String>,
    pub complete_migration_possible: bool,
    pub zero_business_writes: bool,
    pub categories: Vec<CategoryDryRunSummary>,
    pub member_mappings: Vec<MemberMappingPreview>,
    pub ambiguous_member_names: Vec<String>,
    pub attachments: Vec<AttachmentCheckItem>,
    pub conflicts: Vec<ConflictPreviewItem>,
    pub missing_manifest: Vec<MissingManifestItem>,
    pub generated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerCommitInput {
    pub confirmed_dry_run_hash: String,
    #[serde(default)]
    pub locale: Option<String>,
    /// Optional deterministic hook for testing mid-batch interruption + checkpoint resume.
    #[serde(default)]
    pub fail_after_items: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerResumeInput {
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerSupplementInput {
    pub bundle: TowerExportBundle,
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TowerRollbackInput {
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryMigrationResult {
    pub category: String,
    pub imported_count: usize,
    pub deduplicated_count: usize,
    pub skipped_count: usize,
    pub missing_or_restricted_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChecksumEntry {
    pub source_id: String,
    pub target_file_uid: String,
    pub file_name: String,
    pub sha256_hex: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerMigrationReport {
    pub batch_uid: String,
    pub status: String,
    pub locale: String,
    pub headline: String,
    pub complete_migration_possible: bool,
    pub passwords_imported: usize,
    pub checkpoint_index: usize,
    pub total_planned_items: usize,
    pub categories: Vec<CategoryMigrationResult>,
    pub file_checksums: Vec<FileChecksumEntry>,
    pub missing_manifest: Vec<MissingManifestItem>,
    pub generated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreservedManualEdit {
    pub source_type: String,
    pub source_id: String,
    pub target_uid: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerRollbackReport {
    pub batch_uid: String,
    pub status: String,
    pub locale: String,
    pub headline: String,
    pub rolled_back_count: usize,
    pub preserved_manual_edits: Vec<PreservedManualEdit>,
    pub rollback_version_tag: String,
    pub generated_at_ms: i64,
}

#[derive(Clone)]
pub struct TowerMigrationService {
    pool: Arc<DbPool>,
    credentials: CredentialService,
    keyring: MasterKeyRing,
    file_store: FileStore,
}

impl TowerMigrationService {
    pub fn new(
        pool: Arc<DbPool>,
        credentials: CredentialService,
        keyring: MasterKeyRing,
        file_store: FileStore,
    ) -> Self {
        Self {
            pool,
            credentials,
            keyring,
            file_store,
        }
    }

    pub fn scope_preview() -> TowerScopePreview {
        TowerScopePreview {
            read_only: true,
            zero_source_write_guarantee: true,
            declared_scopes: READ_ONLY_TOWER_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            supported_channels: vec!["tower_api".to_owned(), "local_file".to_owned()],
            excluded_fields: vec![
                "passwords".to_owned(),
                "password_hash".to_owned(),
                "session_tokens".to_owned(),
                "api_secrets".to_owned(),
            ],
        }
    }

    /// Register a read-only Tower connection. Strictly rejects write scopes and empty credentials.
    pub async fn create_connection(
        &self,
        actor_uid: &str,
        input: CreateTowerConnectionInput,
    ) -> Result<TowerConnectionSummary, TowerMigrationError> {
        let name = input.name.trim().to_owned();
        let base_url = input.base_url.trim().trim_end_matches('/').to_owned();
        let token = input.access_token.trim().to_owned();
        if name.is_empty() || name.len() > 80 {
            return Err(TowerMigrationError::InvalidInput(
                "invalid connection name".to_owned(),
            ));
        }
        if token.is_empty() {
            return Err(TowerMigrationError::InvalidInput(
                "access_token is required".to_owned(),
            ));
        }
        if !(base_url.starts_with("https://")
            || base_url.starts_with("http://127.0.0.1:")
            || base_url.starts_with("http://localhost:"))
        {
            return Err(TowerMigrationError::InvalidInput(
                "base_url must use https:// or authorized local loopback mock".to_owned(),
            ));
        }
        let scopes: Vec<String> = if input.requested_scopes.is_empty() {
            READ_ONLY_TOWER_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        } else {
            for s in &input.requested_scopes {
                if !s.ends_with(":read") {
                    return Err(TowerMigrationError::InvalidInput(format!(
                        "write scope forbidden in read-only Tower connector: {s}"
                    )));
                }
            }
            input.requested_scopes
        };

        let now = now_ms();
        let cuid = gen_uid("twc");
        let provider_label = format!("tower:{cuid}");
        let secret_summary = self
            .credentials
            .store_provider_secret(&self.keyring, &provider_label, &token, now)
            .await
            .map_err(|e| {
                TowerMigrationError::Upstream(format!(
                    "failed to encrypt tower credential: {}",
                    redact_secrets(&e.to_string())
                ))
            })?;
        let secret_uid = secret_summary.secret_uid;

        let actor = actor_uid.to_owned();
        let scopes_json = serde_json::to_string(&scopes).unwrap_or_else(|_| "[]".to_owned());
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO tower_connections (
                        connection_uid, name, base_url, credential_secret, declared_scopes_json,
                        status, created_by_uid, created_at_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, 'active', ?6, ?7)",
                    params![cuid, name, base_url, secret_uid, scopes_json, actor, now],
                )?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'tower.connection_created', 'allowed', ?3, ?4)",
                    params![gen_uid("req"), actor, format!("connection_uid={cuid}"), now.to_string()],
                )?;
                Ok(TowerConnectionSummary {
                    connection_uid: cuid,
                    name,
                    base_url,
                    declared_scopes: scopes,
                    status: "active".to_owned(),
                    created_by_uid: actor,
                    created_at_ms: now,
                    revoked_at_ms: None,
                })
            })
            .await
            .map_err(TowerMigrationError::Db)
    }

    pub async fn list_connections(
        &self,
    ) -> Result<Vec<TowerConnectionSummary>, TowerMigrationError> {
        self.pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT connection_uid, name, base_url, declared_scopes_json, status,
                            created_by_uid, created_at_ms, revoked_at_ms
                     FROM tower_connections
                     ORDER BY created_at_ms DESC",
                )?;
                let rows = stmt.query_map([], |r| {
                    let sjson: String = r.get(3)?;
                    let scopes = serde_json::from_str(&sjson).unwrap_or_default();
                    Ok(TowerConnectionSummary {
                        connection_uid: r.get(0)?,
                        name: r.get(1)?,
                        base_url: r.get(2)?,
                        declared_scopes: scopes,
                        status: r.get(4)?,
                        created_by_uid: r.get(5)?,
                        created_at_ms: r.get(6)?,
                        revoked_at_ms: r.get(7)?,
                    })
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .map_err(TowerMigrationError::Db)
    }

    /// Revoke a Tower connection immediately: clears stored credential reference,
    /// deletes the encrypted `provider_secrets` row, and blocks all future reads.
    pub async fn revoke_connection(
        &self,
        actor_uid: &str,
        connection_uid: &str,
    ) -> Result<TowerConnectionSummary, TowerMigrationError> {
        let actor = actor_uid.to_owned();
        let cuid = connection_uid.to_owned();
        self.pool
            .write(move |conn| {
                let now = now_ms();
                let tx = conn.unchecked_transaction()?;
                let existing_secret_uid: Option<String> = tx
                    .query_row(
                        "SELECT credential_secret FROM tower_connections WHERE connection_uid = ?1",
                        params![cuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(old_secret_uid) = existing_secret_uid else {
                    return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
                };
                tx.execute(
                    "UPDATE tower_connections
                     SET status = 'revoked', credential_secret = '', revoked_at_ms = ?1
                     WHERE connection_uid = ?2",
                    params![now, cuid],
                )?;
                let provider_label = format!("tower:{cuid}");
                if !old_secret_uid.is_empty() {
                    tx.execute(
                        "DELETE FROM provider_secrets WHERE secret_uid = ?1 OR provider_name = ?2",
                        params![old_secret_uid, provider_label],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM provider_secrets WHERE provider_name = ?1",
                        params![provider_label],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'tower.connection_revoked', 'allowed', ?3, ?4)",
                    params![gen_uid("req"), actor, format!("connection_uid={cuid}"), now.to_string()],
                )?;
                let row = tx.query_row(
                    "SELECT connection_uid, name, base_url, declared_scopes_json, status,
                            created_by_uid, created_at_ms, revoked_at_ms
                     FROM tower_connections WHERE connection_uid = ?1",
                    params![cuid],
                    |r| {
                        let sjson: String = r.get(3)?;
                        let scopes = serde_json::from_str(&sjson).unwrap_or_default();
                        Ok(TowerConnectionSummary {
                            connection_uid: r.get(0)?,
                            name: r.get(1)?,
                            base_url: r.get(2)?,
                            declared_scopes: scopes,
                            status: r.get(4)?,
                            created_by_uid: r.get(5)?,
                            created_at_ms: r.get(6)?,
                            revoked_at_ms: r.get(7)?,
                        })
                    },
                )?;
                tx.commit()?;
                Ok(row)
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TowerMigrationError::NotFound("tower connection not found".to_owned())
                }
                other => TowerMigrationError::Db(other),
            })
    }

    /// Perform a strictly read-only HTTP GET inventory fetch from an active Tower connection.
    pub async fn inventory_from_connection(
        &self,
        actor_uid: &str,
        connection_uid: &str,
    ) -> Result<TowerInventoryReport, TowerMigrationError> {
        let cuid = connection_uid.to_owned();
        let conn_row: Option<(String, String, String)> = self
            .pool
            .read(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT base_url, credential_secret, status
                         FROM tower_connections WHERE connection_uid = ?1",
                        params![cuid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?)
            })
            .await?;

        let Some((base_url, secret_uid, status)) = conn_row else {
            return Err(TowerMigrationError::NotFound(
                "tower connection not found".to_owned(),
            ));
        };
        if status != "active" || secret_uid.is_empty() {
            return Err(TowerMigrationError::ConnectionRevoked(
                "tower connection has been revoked".to_owned(),
            ));
        }

        let access_token = match self
            .credentials
            .decrypt_provider_secret(&self.keyring, &secret_uid)
            .await
        {
            Ok(plain) if !plain.is_empty() => plain,
            Ok(_) | Err(CredentialError::SecretNotFound(_)) => {
                return Err(TowerMigrationError::ConnectionRevoked(
                    "tower connection credential has been revoked".to_owned(),
                ));
            }
            Err(e) => {
                return Err(TowerMigrationError::Upstream(format!(
                    "failed to decrypt tower credential: {}",
                    redact_secrets(&e.to_string())
                )));
            }
        };

        // Strictly read-only HTTP GET (never POST/PUT/PATCH/DELETE to source Tower)
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| TowerMigrationError::Upstream(redact_secrets(&e.to_string())))?;
        let url = format!("{base_url}/api/v1/export-bundle");
        let resp = client
            .get(&url)
            .bearer_auth(&access_token)
            .header("X-Nookrel-Access", "read-only")
            .send()
            .await
            .map_err(|e| TowerMigrationError::Upstream(redact_secrets(&e.to_string())))?;

        if !resp.status().is_success() {
            return Err(TowerMigrationError::Upstream(format!(
                "source Tower returned HTTP {}",
                resp.status()
            )));
        }

        let body_bytes = resp.bytes().await.map_err(|e| {
            TowerMigrationError::Upstream(format!("failed reading Tower body: {e}"))
        })?;
        let mut bundle: TowerExportBundle = serde_json::from_slice(&body_bytes)
            .map_err(|e| TowerMigrationError::Upstream(format!("invalid Tower payload: {e}")))?;
        sanitize_bundle_secrets(&mut bundle);

        self.store_inventory_batch(actor_uid, "tower_api", Some(connection_uid), bundle)
            .await
    }

    /// Local export file import channel — works completely independently even when no Tower
    /// connection exists or after all connections are revoked.
    pub async fn inventory_from_local_bundle(
        &self,
        actor_uid: &str,
        mut bundle: TowerExportBundle,
    ) -> Result<TowerInventoryReport, TowerMigrationError> {
        sanitize_bundle_secrets(&mut bundle);
        self.store_inventory_batch(actor_uid, "local_file", None, bundle)
            .await
    }

    async fn store_inventory_batch(
        &self,
        actor_uid: &str,
        channel: &str,
        connection_uid: Option<&str>,
        bundle: TowerExportBundle,
    ) -> Result<TowerInventoryReport, TowerMigrationError> {
        let now = now_ms();
        let batch_uid = gen_uid("twb");
        let report = build_inventory_report(
            &batch_uid,
            channel,
            connection_uid.map(|s| s.to_owned()),
            &bundle,
            now,
        );
        let inv_json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
        let bundle_json = serde_json::to_string(&bundle).unwrap_or_else(|_| "{}".to_owned());
        let ch = channel.to_owned();
        let cuid_opt = connection_uid.map(|s| s.to_owned());
        let actor = actor_uid.to_owned();
        let buid = batch_uid.clone();

        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO tower_migration_batches (
                        batch_uid, channel, connection_uid, status, inventory_json,
                        source_bundle_json, created_by_uid, created_at_ms, updated_at_ms
                    ) VALUES (?1, ?2, ?3, 'inventoried', ?4, ?5, ?6, ?7, ?7)",
                    params![buid, ch, cuid_opt, inv_json, bundle_json, actor, now],
                )?;
                Ok(())
            })
            .await?;

        Ok(report)
    }

    /// Run a zero-business-write migration dry-run on an inventoried Tower batch.
    /// Evaluates project selection, member mappings (flagging duplicate display names),
    /// conflict strategy, attachment readability/checksums, and missing manifest.
    pub async fn dry_run_batch(
        &self,
        actor_uid: &str,
        batch_uid: &str,
        input: TowerDryRunInput,
    ) -> Result<TowerDryRunReport, TowerMigrationError> {
        let strategy = if input.conflict_strategy.trim().is_empty() {
            "skip".to_owned()
        } else {
            input.conflict_strategy.trim().to_owned()
        };
        if !matches!(strategy.as_str(), "skip" | "rename" | "overwrite_by_source") {
            return Err(TowerMigrationError::InvalidInput(format!(
                "invalid conflict_strategy: {strategy} (expected skip, rename, or overwrite_by_source)"
            )));
        }

        let buid = batch_uid.to_owned();
        let (bundle_json, existing_users, existing_projects, existing_imported) = self
            .pool
            .read(move |conn| {
                let bundle_opt: Option<String> = conn
                    .query_row(
                        "SELECT source_bundle_json FROM tower_migration_batches WHERE batch_uid = ?1",
                        params![buid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(bjson) = bundle_opt else {
                    return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
                };

                let mut u_stmt = conn.prepare("SELECT user_uid FROM users")?;
                let users: HashSet<String> = u_stmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<HashSet<_>, _>>()?;

                let mut p_stmt =
                    conn.prepare("SELECT name, project_uid FROM projects WHERE status != 'deleted'")?;
                let mut projs: HashMap<String, String> = HashMap::new();
                let p_rows = p_stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                for row in p_rows {
                    let (name, puid) = row?;
                    projs.insert(name.trim().to_lowercase(), puid);
                }

                let mut i_stmt = conn.prepare(
                    "SELECT source_type, source_id, target_uid
                     FROM tower_migration_items
                     WHERE status = 'imported'",
                )?;
                let mut imported: HashMap<(String, String), String> = HashMap::new();
                let i_rows = i_stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?;
                for row in i_rows {
                    let (st, sid, tuid) = row?;
                    imported.insert((st, sid), tuid);
                }

                Ok((bjson, users, projs, imported))
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TowerMigrationError::NotFound("tower migration batch not found".to_owned())
                }
                other => TowerMigrationError::Db(other),
            })?;

        let bundle: TowerExportBundle = serde_json::from_str(&bundle_json).map_err(|e| {
            TowerMigrationError::InvalidInput(format!("corrupt stored source bundle: {e}"))
        })?;

        let selected_set: HashSet<String> = if input.selected_project_source_ids.is_empty() {
            bundle
                .projects
                .iter()
                .map(|p| p.source_id.clone())
                .collect()
        } else {
            let valid_ids: HashSet<&str> = bundle
                .projects
                .iter()
                .map(|p| p.source_id.as_str())
                .collect();
            for sid in &input.selected_project_source_ids {
                if !valid_ids.contains(sid.as_str()) {
                    return Err(TowerMigrationError::InvalidInput(format!(
                        "selected project source_id not in inventory: {sid}"
                    )));
                }
            }
            input.selected_project_source_ids.iter().cloned().collect()
        };
        let mut selected_list: Vec<String> = selected_set.iter().cloned().collect();
        selected_list.sort();

        // 1. Member mapping & duplicate display-name detection
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for m in &bundle.members {
            let norm = m.display_name.trim().to_lowercase();
            *name_counts.entry(norm).or_insert(0) += 1;
        }
        let mut ambiguous_member_names: Vec<String> = name_counts
            .iter()
            .filter(|(_, c)| **c > 1)
            .map(|(n, _)| n.clone())
            .collect();
        ambiguous_member_names.sort();

        let mut member_previews = Vec::with_capacity(bundle.members.len());
        let mut blocking_reasons = Vec::new();
        for m in &bundle.members {
            let norm = m.display_name.trim().to_lowercase();
            let dup = name_counts.get(&norm).copied().unwrap_or(0) > 1;
            let mapped_raw = input.member_mappings.get(&m.source_id).map(|s| s.trim());
            let (status, mapped_target_uid, requires_disambiguation) = match mapped_raw {
                Some("unmapped") => ("unmapped".to_owned(), Some("unmapped".to_owned()), false),
                Some(tuid) if !tuid.is_empty() => {
                    if existing_users.contains(tuid) {
                        ("mapped".to_owned(), Some(tuid.to_owned()), false)
                    } else {
                        blocking_reasons.push(format!(
                            "member {} mapped to unknown target user {}",
                            m.source_id, tuid
                        ));
                        ("invalid_target".to_owned(), Some(tuid.to_owned()), false)
                    }
                }
                _ => {
                    if dup {
                        blocking_reasons.push(format!(
                            "duplicate display name '{}' for member {} requires explicit mapping",
                            m.display_name, m.source_id
                        ));
                        ("ambiguous_unmapped".to_owned(), None, true)
                    } else {
                        ("unmapped".to_owned(), None, false)
                    }
                }
            };
            member_previews.push(MemberMappingPreview {
                source_id: m.source_id.clone(),
                display_name: m.display_name.clone(),
                email: m.email.clone(),
                duplicate_display_name: dup,
                mapped_target_uid,
                status,
                requires_disambiguation,
            });
        }

        if selected_list.is_empty() {
            blocking_reasons.push("no projects selected for migration".to_owned());
        }

        // 2. Scope items to selected projects
        let projects: Vec<&TowerSourceProject> = bundle
            .projects
            .iter()
            .filter(|p| selected_set.contains(&p.source_id))
            .collect();
        let lists: Vec<&TowerSourceList> = bundle
            .lists
            .iter()
            .filter(|l| selected_set.contains(&l.project_source_id))
            .collect();
        let tasks: Vec<&TowerSourceTask> = bundle
            .tasks
            .iter()
            .filter(|t| selected_set.contains(&t.project_source_id))
            .collect();
        let docs: Vec<&TowerSourceDoc> = bundle
            .docs
            .iter()
            .filter(|d| selected_set.contains(&d.project_source_id))
            .collect();
        let comments: Vec<&TowerSourceComment> = bundle
            .comments
            .iter()
            .filter(|c| selected_set.contains(&c.project_source_id))
            .collect();
        let attachments: Vec<&TowerSourceAttachment> = bundle
            .attachments
            .iter()
            .filter(|a| selected_set.contains(&a.project_source_id))
            .collect();
        let tables: Vec<&TowerSourceTable> = bundle
            .tables
            .iter()
            .filter(|t| selected_set.contains(&t.project_source_id))
            .collect();

        // 3. Conflict detection & attachment verification & missing manifest
        let mut conflicts = Vec::new();
        let mut missing_manifest = Vec::new();
        let mut attachment_checks = Vec::with_capacity(attachments.len());

        let mut check_conflict = |source_type: &str,
                                  source_id: &str,
                                  label: &str,
                                  name_collision: Option<&String>|
         -> (bool, bool) {
            if let Some(existing_tuid) =
                existing_imported.get(&(source_type.to_owned(), source_id.to_owned()))
            {
                conflicts.push(ConflictPreviewItem {
                    source_type: source_type.to_owned(),
                    source_id: source_id.to_owned(),
                    name_or_title: label.to_owned(),
                    conflict_kind: "already_imported".to_owned(),
                    existing_target_uid: existing_tuid.clone(),
                    planned_action: strategy.clone(),
                });
                return (true, strategy == "skip");
            }
            if let Some(existing_puid) = name_collision {
                conflicts.push(ConflictPreviewItem {
                    source_type: source_type.to_owned(),
                    source_id: source_id.to_owned(),
                    name_or_title: label.to_owned(),
                    conflict_kind: "project_name_exists".to_owned(),
                    existing_target_uid: existing_puid.clone(),
                    planned_action: strategy.clone(),
                });
                return (true, strategy == "skip");
            }
            (false, false)
        };

        let mut proj_conflicts = 0usize;
        let mut proj_skipped = 0usize;
        for p in &projects {
            let name_hit = existing_projects.get(&p.name.trim().to_lowercase());
            let (is_conf, is_skip) = check_conflict("project", &p.source_id, &p.name, name_hit);
            if is_conf {
                proj_conflicts += 1;
            }
            if is_skip {
                proj_skipped += 1;
            }
        }

        let mut list_conflicts = 0usize;
        let mut list_skipped = 0usize;
        for l in &lists {
            let (is_conf, is_skip) = check_conflict("list", &l.source_id, &l.name, None);
            if is_conf {
                list_conflicts += 1;
            }
            if is_skip {
                list_skipped += 1;
            }
        }

        let mut task_conflicts = 0usize;
        let mut task_skipped = 0usize;
        for t in &tasks {
            let (is_conf, is_skip) = check_conflict("task", &t.source_id, &t.title, None);
            if is_conf {
                task_conflicts += 1;
            }
            if is_skip {
                task_skipped += 1;
            }
        }

        let mut doc_conflicts = 0usize;
        let mut doc_skipped = 0usize;
        for d in &docs {
            let (is_conf, is_skip) = check_conflict("doc", &d.source_id, &d.title, None);
            if is_conf {
                doc_conflicts += 1;
            }
            if is_skip {
                doc_skipped += 1;
            }
        }

        let mut comment_conflicts = 0usize;
        let mut comment_skipped = 0usize;
        for c in &comments {
            let (is_conf, is_skip) = check_conflict("comment", &c.source_id, &c.body, None);
            if is_conf {
                comment_conflicts += 1;
            }
            if is_skip {
                comment_skipped += 1;
            }
        }

        let mut att_conflicts = 0usize;
        let mut att_skipped = 0usize;
        let mut att_ready = 0usize;
        let mut att_missing = 0usize;
        for a in &attachments {
            if !a.accessible {
                att_missing += 1;
                let reason = a
                    .inaccessible_reason
                    .clone()
                    .unwrap_or_else(|| "attachment inaccessible at source".to_owned());
                attachment_checks.push(AttachmentCheckItem {
                    source_id: a.source_id.clone(),
                    project_source_id: a.project_source_id.clone(),
                    file_name: a.file_name.clone(),
                    size_bytes: a.size_bytes,
                    accessible: false,
                    checksum_valid: false,
                    status: "inaccessible".to_owned(),
                    reason: Some(reason.clone()),
                });
                missing_manifest.push(MissingManifestItem {
                    category: "attachments".to_owned(),
                    source_id: Some(a.source_id.clone()),
                    label: a.file_name.clone(),
                    reason,
                    requires_local_supplement: true,
                });
                continue;
            }

            let Some(ref content) = a.content_utf8 else {
                att_missing += 1;
                let reason = "attachment content payload missing".to_owned();
                attachment_checks.push(AttachmentCheckItem {
                    source_id: a.source_id.clone(),
                    project_source_id: a.project_source_id.clone(),
                    file_name: a.file_name.clone(),
                    size_bytes: a.size_bytes,
                    accessible: true,
                    checksum_valid: false,
                    status: "missing_content".to_owned(),
                    reason: Some(reason.clone()),
                });
                missing_manifest.push(MissingManifestItem {
                    category: "attachments".to_owned(),
                    source_id: Some(a.source_id.clone()),
                    label: a.file_name.clone(),
                    reason,
                    requires_local_supplement: true,
                });
                continue;
            };

            let mut checksum_valid = true;
            let mut size_valid = true;
            if !a.sha256_hex.trim().is_empty() {
                let computed = sha256_hex(content.as_bytes());
                if !computed.eq_ignore_ascii_case(a.sha256_hex.trim()) {
                    checksum_valid = false;
                }
            }
            if a.size_bytes > 0 && a.size_bytes != content.len() as u64 {
                size_valid = false;
            }

            if !checksum_valid {
                att_missing += 1;
                let reason = "attachment sha256 checksum mismatch".to_owned();
                attachment_checks.push(AttachmentCheckItem {
                    source_id: a.source_id.clone(),
                    project_source_id: a.project_source_id.clone(),
                    file_name: a.file_name.clone(),
                    size_bytes: a.size_bytes,
                    accessible: true,
                    checksum_valid: false,
                    status: "checksum_mismatch".to_owned(),
                    reason: Some(reason.clone()),
                });
                missing_manifest.push(MissingManifestItem {
                    category: "attachments".to_owned(),
                    source_id: Some(a.source_id.clone()),
                    label: a.file_name.clone(),
                    reason,
                    requires_local_supplement: true,
                });
                continue;
            }

            if !size_valid {
                att_missing += 1;
                let reason = "attachment size mismatch".to_owned();
                attachment_checks.push(AttachmentCheckItem {
                    source_id: a.source_id.clone(),
                    project_source_id: a.project_source_id.clone(),
                    file_name: a.file_name.clone(),
                    size_bytes: a.size_bytes,
                    accessible: true,
                    checksum_valid: true,
                    status: "size_mismatch".to_owned(),
                    reason: Some(reason.clone()),
                });
                missing_manifest.push(MissingManifestItem {
                    category: "attachments".to_owned(),
                    source_id: Some(a.source_id.clone()),
                    label: a.file_name.clone(),
                    reason,
                    requires_local_supplement: true,
                });
                continue;
            }

            let (is_conf, is_skip) = check_conflict("attachment", &a.source_id, &a.file_name, None);
            if is_conf {
                att_conflicts += 1;
            }
            if is_skip {
                att_skipped += 1;
            } else {
                att_ready += 1;
            }
            attachment_checks.push(AttachmentCheckItem {
                source_id: a.source_id.clone(),
                project_source_id: a.project_source_id.clone(),
                file_name: a.file_name.clone(),
                size_bytes: a.size_bytes,
                accessible: true,
                checksum_valid: true,
                status: "ready".to_owned(),
                reason: None,
            });
        }

        let mut table_conflicts = 0usize;
        let mut table_skipped = 0usize;
        for tb in &tables {
            let (is_conf, is_skip) = check_conflict("table", &tb.source_id, &tb.name, None);
            if is_conf {
                table_conflicts += 1;
            }
            if is_skip {
                table_skipped += 1;
            }
        }

        // 4. Category summaries (all 8 categories explicitly reported; missing/restricted NEVER counted in will_write_count)
        let build_cat = |cat: &str,
                         source_count: usize,
                         will_write_base: usize,
                         conflict_count: usize,
                         skipped_count: usize,
                         extra_missing: usize,
                         manifest: &mut Vec<MissingManifestItem>|
         -> CategoryDryRunSummary {
            let restriction = bundle.category_restrictions.get(cat);
            let readable = restriction.map(|r| r.readable).unwrap_or(true);
            let restricted_count = restriction.map(|r| r.restricted_count).unwrap_or(0);
            let missing_or_restricted = restricted_count.max(extra_missing);
            let requires_local_supplement = !readable || missing_or_restricted > 0;
            if !readable || restricted_count > 0 {
                let reason = restriction
                    .and_then(|r| r.reason.clone())
                    .unwrap_or_else(|| {
                        format!("source category '{cat}' is not exposed or restricted")
                    });
                manifest.push(MissingManifestItem {
                    category: cat.to_owned(),
                    source_id: None,
                    label: format!("category:{cat}"),
                    reason,
                    requires_local_supplement: true,
                });
            }
            let will_write_count = if !readable { 0 } else { will_write_base };
            CategoryDryRunSummary {
                category: cat.to_owned(),
                readable,
                source_count,
                will_write_count,
                conflict_count,
                skipped_count,
                missing_or_restricted_count: missing_or_restricted,
                requires_local_supplement,
            }
        };

        let mapped_members_count = member_previews
            .iter()
            .filter(|m| m.status == "mapped")
            .count();
        let categories = vec![
            build_cat(
                "projects",
                projects.len(),
                projects.len().saturating_sub(proj_skipped),
                proj_conflicts,
                proj_skipped,
                0,
                &mut missing_manifest,
            ),
            build_cat(
                "tasks",
                tasks.len(),
                tasks.len().saturating_sub(task_skipped),
                task_conflicts,
                task_skipped,
                0,
                &mut missing_manifest,
            ),
            build_cat(
                "lists",
                lists.len(),
                lists.len().saturating_sub(list_skipped),
                list_conflicts,
                list_skipped,
                0,
                &mut missing_manifest,
            ),
            build_cat(
                "docs",
                docs.len(),
                docs.len().saturating_sub(doc_skipped),
                doc_conflicts,
                doc_skipped,
                0,
                &mut missing_manifest,
            ),
            build_cat(
                "members",
                bundle.members.len(),
                mapped_members_count,
                0,
                bundle.members.len().saturating_sub(mapped_members_count),
                0,
                &mut missing_manifest,
            ),
            build_cat(
                "comments",
                comments.len(),
                comments.len().saturating_sub(comment_skipped),
                comment_conflicts,
                comment_skipped,
                0,
                &mut missing_manifest,
            ),
            build_cat(
                "attachments",
                attachments.len(),
                att_ready,
                att_conflicts,
                att_skipped,
                att_missing,
                &mut missing_manifest,
            ),
            build_cat(
                "tables",
                tables.len(),
                tables.len().saturating_sub(table_skipped),
                table_conflicts,
                table_skipped,
                0,
                &mut missing_manifest,
            ),
        ];

        // 5. Deterministic dry_run_hash
        let canonical_mappings: BTreeMap<&String, &String> = input.member_mappings.iter().collect();
        let hash_input = serde_json::json!({
            "batch_uid": batch_uid,
            "conflict_strategy": strategy,
            "selected_project_source_ids": selected_list,
            "member_mappings": canonical_mappings,
            "bundle_sha256": sha256_hex(bundle_json.as_bytes()),
        });
        let dry_run_hash = sha256_hex(hash_input.to_string().as_bytes());

        let complete_migration_possible = missing_manifest.is_empty();
        let now = now_ms();
        let report = TowerDryRunReport {
            batch_uid: batch_uid.to_owned(),
            dry_run_hash,
            conflict_strategy: strategy,
            selected_project_source_ids: selected_list,
            can_commit: blocking_reasons.is_empty(),
            blocking_reasons,
            complete_migration_possible,
            zero_business_writes: true,
            categories,
            member_mappings: member_previews,
            ambiguous_member_names,
            attachments: attachment_checks,
            conflicts,
            missing_manifest,
            generated_at_ms: now,
        };

        // Only update migration batch metadata — ZERO writes to any business tables.
        let report_json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
        let mapping_json = serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_owned());
        let buid_w = batch_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE tower_migration_batches
                     SET status = 'dry_run', dry_run_json = ?1, mapping_json = ?2, updated_at_ms = ?3
                     WHERE batch_uid = ?4",
                    params![report_json, mapping_json, now, buid_w],
                )?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'tower.migration_dry_run', 'allowed', ?3, ?4)",
                    params![
                        gen_uid("req"),
                        actor,
                        format!("batch_uid={buid_w}"),
                        now.to_string()
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(report)
    }

    /// Execute a manually confirmed Tower migration batch.
    /// Requires `confirmed_dry_run_hash` matching the stored dry-run report with `can_commit == true`.
    /// Deduplicates by `(source_type, source_id)`, preserves original author & timestamps,
    /// strictly excludes all passwords, and supports checkpoint interruption + resume.
    pub async fn commit_batch(
        &self,
        actor_uid: &str,
        batch_uid: &str,
        input: TowerCommitInput,
    ) -> Result<TowerMigrationReport, TowerMigrationError> {
        let locale = normalize_locale(input.locale.as_deref());
        let buid = batch_uid.to_owned();
        let (dry_run_json, mapping_json, bundle_json) = self
            .pool
            .read(move |conn| {
                let row: Option<(String, String, String)> = conn
                    .query_row(
                        "SELECT dry_run_json, mapping_json, source_bundle_json
                         FROM tower_migration_batches WHERE batch_uid = ?1",
                        params![buid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                row.ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TowerMigrationError::NotFound("tower migration batch not found".to_owned())
                }
                other => TowerMigrationError::Db(other),
            })?;

        let dry_run: TowerDryRunReport = serde_json::from_str(&dry_run_json).map_err(|_| {
            TowerMigrationError::Conflict(
                "dry-run must be executed and confirmed before commit".to_owned(),
            )
        })?;
        if !dry_run.can_commit {
            return Err(TowerMigrationError::Conflict(format!(
                "dry-run has unresolved blocking issues: {}",
                dry_run.blocking_reasons.join("; ")
            )));
        }
        if input.confirmed_dry_run_hash.trim() != dry_run.dry_run_hash {
            return Err(TowerMigrationError::Conflict(
                "confirmed_dry_run_hash does not match latest dry-run report".to_owned(),
            ));
        }

        let mapping: TowerDryRunInput = serde_json::from_str(&mapping_json).unwrap_or_default();
        let mut bundle: TowerExportBundle = serde_json::from_str(&bundle_json).map_err(|e| {
            TowerMigrationError::InvalidInput(format!("corrupt stored source bundle: {e}"))
        })?;
        sanitize_bundle_secrets(&mut bundle);

        self.execute_import_pass(
            actor_uid,
            batch_uid,
            &dry_run,
            &mapping,
            &bundle,
            &locale,
            input.fail_after_items,
            false,
        )
        .await
    }

    /// Resume a partially completed or failed migration batch from its saved checkpoint
    /// without duplicating any previously imported `(source_type, source_id)` items.
    pub async fn resume_batch(
        &self,
        actor_uid: &str,
        batch_uid: &str,
        input: TowerResumeInput,
    ) -> Result<TowerMigrationReport, TowerMigrationError> {
        let locale = normalize_locale(input.locale.as_deref());
        let buid = batch_uid.to_owned();
        let (dry_run_json, mapping_json, bundle_json, status) = self
            .pool
            .read(move |conn| {
                let row: Option<(String, String, String, String)> = conn
                    .query_row(
                        "SELECT dry_run_json, mapping_json, source_bundle_json, status
                         FROM tower_migration_batches WHERE batch_uid = ?1",
                        params![buid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                row.ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TowerMigrationError::NotFound("tower migration batch not found".to_owned())
                }
                other => TowerMigrationError::Db(other),
            })?;

        if !matches!(status.as_str(), "partial" | "failed" | "completed") {
            return Err(TowerMigrationError::Conflict(format!(
                "batch status '{status}' cannot be resumed"
            )));
        }

        let dry_run: TowerDryRunReport = serde_json::from_str(&dry_run_json).map_err(|_| {
            TowerMigrationError::Conflict("missing dry-run snapshot for resume".to_owned())
        })?;
        let mapping: TowerDryRunInput = serde_json::from_str(&mapping_json).unwrap_or_default();
        let mut bundle: TowerExportBundle = serde_json::from_str(&bundle_json).map_err(|e| {
            TowerMigrationError::InvalidInput(format!("corrupt stored source bundle: {e}"))
        })?;
        sanitize_bundle_secrets(&mut bundle);

        self.execute_import_pass(
            actor_uid, batch_uid, &dry_run, &mapping, &bundle, &locale, None, false,
        )
        .await
    }

    /// Supplement missing categories (e.g., tables or previously restricted attachments)
    /// into an existing migration batch via local export file channel.
    pub async fn supplement_batch(
        &self,
        actor_uid: &str,
        batch_uid: &str,
        mut input: TowerSupplementInput,
    ) -> Result<TowerMigrationReport, TowerMigrationError> {
        sanitize_bundle_secrets(&mut input.bundle);
        let locale = normalize_locale(input.locale.as_deref());
        let buid = batch_uid.to_owned();
        let (dry_run_json, mapping_json) = self
            .pool
            .read(move |conn| {
                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT dry_run_json, mapping_json
                         FROM tower_migration_batches WHERE batch_uid = ?1",
                        params![buid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                row.ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TowerMigrationError::NotFound("tower migration batch not found".to_owned())
                }
                other => TowerMigrationError::Db(other),
            })?;

        let dry_run: TowerDryRunReport = serde_json::from_str(&dry_run_json)
            .map_err(|_| TowerMigrationError::Conflict("batch has no dry-run state".to_owned()))?;
        let mapping: TowerDryRunInput = serde_json::from_str(&mapping_json).unwrap_or_default();

        self.execute_import_pass(
            actor_uid,
            batch_uid,
            &dry_run,
            &mapping,
            &input.bundle,
            &locale,
            None,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_import_pass(
        &self,
        actor_uid: &str,
        batch_uid: &str,
        dry_run: &TowerDryRunReport,
        mapping: &TowerDryRunInput,
        bundle: &TowerExportBundle,
        locale: &str,
        fail_after_items: Option<usize>,
        is_supplement: bool,
    ) -> Result<TowerMigrationReport, TowerMigrationError> {
        let selected_set: HashSet<String> = dry_run
            .selected_project_source_ids
            .iter()
            .cloned()
            .collect();
        let strategy = dry_run.conflict_strategy.clone();
        let member_mappings = mapping.member_mappings.clone();
        let bundle_cl = bundle.clone();
        let dry_run_cl = dry_run.clone();
        let actor = actor_uid.to_owned();
        let buid = batch_uid.to_owned();
        let loc = locale.to_owned();
        let file_store = self.file_store.clone();

        let report: Result<TowerMigrationReport, TowerMigrationError> = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<TowerMigrationReport, TowerMigrationError> {
                let now = now_ms();
                let actor_user_id: i64 = conn.query_row(
                    "SELECT id FROM users WHERE user_uid = ?1",
                    params![actor],
                    |r| r.get(0),
                )?;

                // Load valid user uid -> integer id map
                let mut user_ids: HashMap<String, i64> = HashMap::new();
                {
                    let mut u_stmt = conn.prepare("SELECT user_uid, id FROM users")?;
                    let rows = u_stmt.query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })?;
                    for row in rows {
                        let (uid, id) = row?;
                        user_ids.insert(uid, id);
                    }
                }

                // Helper to resolve source author -> (uid_for_db, user_id_for_projects, raw_author_label)
                let resolve_author = |author_source_id: &str| -> (String, i64, String) {
                    if let Some(mapped) = member_mappings.get(author_source_id) {
                        let trimmed = mapped.trim();
                        if trimmed != "unmapped"
                            && let Some(&uid_num) = user_ids.get(trimmed)
                        {
                            return (trimmed.to_owned(), uid_num, author_source_id.to_owned());
                        }
                    }
                    let label = if author_source_id.trim().is_empty() {
                        actor.clone()
                    } else {
                        format!("tower:{}", author_source_id.trim())
                    };
                    (label, actor_user_id, author_source_id.to_owned())
                };

                // Load already-imported project source_id -> (project_id, project_uid)
                let mut proj_map: HashMap<String, (i64, String)> = HashMap::new();
                {
                    let mut p_stmt = conn.prepare(
                        "SELECT i.source_id, p.id, p.project_uid
                         FROM tower_migration_items i
                         JOIN projects p ON p.project_uid = i.target_uid
                         WHERE i.source_type = 'project' AND i.status = 'imported'",
                    )?;
                    let rows = p_stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?;
                    for row in rows {
                        let (sid, pid, puid) = row?;
                        proj_map.insert(sid, (pid, puid));
                    }
                }

                // Load already-imported list source_id -> list_id
                let mut list_map: HashMap<String, i64> = HashMap::new();
                {
                    let mut l_stmt = conn.prepare(
                        "SELECT i.source_id, l.id
                         FROM tower_migration_items i
                         JOIN task_lists l ON l.list_uid = i.target_uid
                         WHERE i.source_type = 'list' AND i.status = 'imported'",
                    )?;
                    let rows = l_stmt.query_map([], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })?;
                    for row in rows {
                        let (sid, lid) = row?;
                        list_map.insert(sid, lid);
                    }
                }

                // Load already-imported task/doc target_uids for comment linking
                let mut target_uid_map: HashMap<(String, String), String> = HashMap::new();
                {
                    let mut t_stmt = conn.prepare(
                        "SELECT source_type, source_id, target_uid
                         FROM tower_migration_items
                         WHERE status = 'imported'",
                    )?;
                    let rows = t_stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?;
                    for row in rows {
                        let (st, sid, tuid) = row?;
                        target_uid_map.insert((st, sid), tuid);
                    }
                }

                let mut imported_counts: HashMap<&'static str, usize> = HashMap::new();
                let mut dedup_counts: HashMap<&'static str, usize> = HashMap::new();
                let mut skipped_counts: HashMap<&'static str, usize> = HashMap::new();
                let mut file_checksums: Vec<FileChecksumEntry> = Vec::new();
                let mut processed_new_items = 0usize;
                let mut interrupted = false;

                let upsert_item_with_version = |conn: &rusqlite::Connection,
                                                source_type: &str,
                                                source_id: &str,
                                                target_uid: &str,
                                                target_project_uid: &str,
                                                imported_version: i64,
                                                source_author: &str,
                                                source_ts: i64,
                                                checksum: &str|
                 -> Result<(), rusqlite::Error> {
                    conn.execute(
                        "INSERT INTO tower_migration_items (
                            batch_uid, source_type, source_id, target_uid, target_project_uid,
                            imported_version, source_author, source_created_at_ms, checksum, status, error_reason
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'imported', '')
                         ON CONFLICT(source_type, source_id) DO UPDATE SET
                            batch_uid = excluded.batch_uid,
                            target_uid = excluded.target_uid,
                            target_project_uid = excluded.target_project_uid,
                            imported_version = excluded.imported_version,
                            source_author = excluded.source_author,
                            source_created_at_ms = excluded.source_created_at_ms,
                            checksum = excluded.checksum,
                            status = 'imported',
                            error_reason = ''",
                        params![
                            buid,
                            source_type,
                            source_id,
                            target_uid,
                            target_project_uid,
                            imported_version,
                            source_author,
                            source_ts,
                            checksum
                        ],
                    )?;
                    Ok(())
                };

                let upsert_item = |conn: &rusqlite::Connection,
                                   source_type: &str,
                                   source_id: &str,
                                   target_uid: &str,
                                   target_project_uid: &str,
                                   source_author: &str,
                                   source_ts: i64,
                                   checksum: &str|
                 -> Result<(), rusqlite::Error> {
                    upsert_item_with_version(
                        conn,
                        source_type,
                        source_id,
                        target_uid,
                        target_project_uid,
                        1,
                        source_author,
                        source_ts,
                        checksum,
                    )
                };

                // 1. Projects
                for p in bundle_cl
                    .projects
                    .iter()
                    .filter(|p| is_supplement || selected_set.contains(&p.source_id))
                {
                    if let Some(cap) = fail_after_items
                        && processed_new_items >= cap
                    {
                        interrupted = true;
                        break;
                    }
                    if let Some(existing_puid) =
                        target_uid_map.get(&("project".to_owned(), p.source_id.clone())).cloned()
                    {
                        if strategy == "overwrite_by_source" {
                            let (_, _, raw_author) = resolve_author(&p.author_source_id);
                            let ts = if p.created_at_ms > 0 { p.created_at_ms } else { now };
                            conn.execute(
                                "UPDATE projects
                                 SET name = ?1, description = ?2, status = 'active', updated_at_ms = ?3
                                 WHERE project_uid = ?4",
                                params![p.name, p.description, ts, existing_puid],
                            )?;
                            upsert_item(
                                conn,
                                "project",
                                &p.source_id,
                                &existing_puid,
                                &existing_puid,
                                &raw_author,
                                ts,
                                "",
                            )?;
                            *imported_counts.entry("projects").or_insert(0) += 1;
                            processed_new_items += 1;
                        } else {
                            *dedup_counts.entry("projects").or_insert(0) += 1;
                        }
                        continue;
                    }
                    let name_exists: bool = conn.query_row(
                        "SELECT COUNT(1) > 0 FROM projects WHERE LOWER(TRIM(name)) = LOWER(TRIM(?1)) AND status != 'deleted'",
                        params![p.name],
                        |r| r.get(0),
                    )?;
                    if name_exists && strategy == "skip" {
                        *skipped_counts.entry("projects").or_insert(0) += 1;
                        continue;
                    }
                    let final_name = if name_exists && strategy == "rename" {
                        format!("{} (Tower)", p.name)
                    } else {
                        p.name.clone()
                    };
                    let (_, creator_id, raw_author) = resolve_author(&p.author_source_id);
                    let ts = if p.created_at_ms > 0 { p.created_at_ms } else { now };
                    let puid = gen_uid("prj");
                    conn.execute(
                        "INSERT INTO projects (project_uid, name, description, visibility, status, created_by_user_id, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, 'team', 'active', ?4, ?5, ?5)",
                        params![puid, final_name, p.description, creator_id, ts],
                    )?;
                    let pid = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT OR IGNORE INTO project_memberships (project_id, subject_uid, subject_kind, role)
                         VALUES (?1, ?2, 'human', 'project_admin')",
                        params![pid, actor],
                    )?;
                    upsert_item(conn, "project", &p.source_id, &puid, &puid, &raw_author, ts, "")?;
                    proj_map.insert(p.source_id.clone(), (pid, puid.clone()));
                    target_uid_map.insert(("project".to_owned(), p.source_id.clone()), puid);
                    *imported_counts.entry("projects").or_insert(0) += 1;
                    processed_new_items += 1;
                }

                // 2. Task lists
                if !interrupted {
                    for l in bundle_cl
                        .lists
                        .iter()
                        .filter(|l| is_supplement || selected_set.contains(&l.project_source_id))
                    {
                        if let Some(cap) = fail_after_items
                            && processed_new_items >= cap
                        {
                            interrupted = true;
                            break;
                        }
                        if let Some(existing_luid) =
                            target_uid_map.get(&("list".to_owned(), l.source_id.clone())).cloned()
                        {
                            if strategy == "overwrite_by_source" {
                                let Some((_, puid)) = proj_map.get(&l.project_source_id) else {
                                    *skipped_counts.entry("lists").or_insert(0) += 1;
                                    continue;
                                };
                                conn.execute(
                                    "UPDATE task_lists
                                     SET name = ?1, sort_order = ?2, updated_at_ms = ?3, deleted_at_ms = NULL
                                     WHERE list_uid = ?4",
                                    params![l.name, l.sort_order, now, existing_luid],
                                )?;
                                upsert_item(
                                    conn,
                                    "list",
                                    &l.source_id,
                                    &existing_luid,
                                    puid,
                                    "",
                                    now,
                                    "",
                                )?;
                                *imported_counts.entry("lists").or_insert(0) += 1;
                                processed_new_items += 1;
                            } else {
                                *dedup_counts.entry("lists").or_insert(0) += 1;
                            }
                            continue;
                        }
                        let Some(&(pid, ref puid)) = proj_map.get(&l.project_source_id) else {
                            *skipped_counts.entry("lists").or_insert(0) += 1;
                            continue;
                        };
                        let luid = gen_uid("lst");
                        conn.execute(
                            "INSERT INTO task_lists (list_uid, project_id, name, sort_order, created_by_uid, created_at_ms, updated_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                            params![luid, pid, l.name, l.sort_order, actor, now],
                        )?;
                        let lid = conn.last_insert_rowid();
                        upsert_item(conn, "list", &l.source_id, &luid, puid, "", now, "")?;
                        list_map.insert(l.source_id.clone(), lid);
                        target_uid_map.insert(("list".to_owned(), l.source_id.clone()), luid);
                        *imported_counts.entry("lists").or_insert(0) += 1;
                        processed_new_items += 1;
                    }
                }

                // 3. Tasks
                if !interrupted {
                    for t in bundle_cl
                        .tasks
                        .iter()
                        .filter(|t| is_supplement || selected_set.contains(&t.project_source_id))
                    {
                        if let Some(cap) = fail_after_items
                            && processed_new_items >= cap
                        {
                            interrupted = true;
                            break;
                        }
                        if let Some(existing_tuid) =
                            target_uid_map.get(&("task".to_owned(), t.source_id.clone())).cloned()
                        {
                            if strategy == "overwrite_by_source" {
                                let Some((_, puid)) = proj_map.get(&t.project_source_id) else {
                                    *skipped_counts.entry("tasks").or_insert(0) += 1;
                                    continue;
                                };
                                let list_id = t
                                    .list_source_id
                                    .as_deref()
                                    .and_then(|lsid| list_map.get(lsid).copied());
                                let (author_uid, _, raw_author) = resolve_author(&t.author_source_id);
                                let assignee_uid = t.assignee_source_id.as_deref().and_then(|asid| {
                                    member_mappings
                                        .get(asid)
                                        .map(|s| s.trim().to_owned())
                                        .filter(|s| s != "unmapped" && user_ids.contains_key(s))
                                });
                                let assignee_kind = assignee_uid.as_ref().map(|_| "human");
                                let ts = if t.created_at_ms > 0 { t.created_at_ms } else { now };
                                let norm_status = normalize_task_status(&t.status);
                                conn.execute(
                                    "UPDATE tasks
                                     SET list_id = ?1, title = ?2, description = ?3, status = ?4,
                                         assignee_uid = ?5, assignee_kind = ?6, updated_by_uid = ?7,
                                         updated_at_ms = ?8, deleted_at_ms = NULL, version = version + 1
                                     WHERE task_uid = ?9",
                                    params![
                                        list_id,
                                        t.title,
                                        t.description,
                                        norm_status,
                                        assignee_uid,
                                        assignee_kind,
                                        author_uid,
                                        ts,
                                        existing_tuid
                                    ],
                                )?;
                                let new_ver: i64 = conn
                                    .query_row(
                                        "SELECT version FROM tasks WHERE task_uid = ?1",
                                        params![existing_tuid],
                                        |r| r.get(0),
                                    )
                                    .unwrap_or(1);
                                upsert_item_with_version(
                                    conn,
                                    "task",
                                    &t.source_id,
                                    &existing_tuid,
                                    puid,
                                    new_ver,
                                    &raw_author,
                                    ts,
                                    "",
                                )?;
                                *imported_counts.entry("tasks").or_insert(0) += 1;
                                processed_new_items += 1;
                            } else {
                                *dedup_counts.entry("tasks").or_insert(0) += 1;
                            }
                            continue;
                        }
                        let Some(&(pid, ref puid)) = proj_map.get(&t.project_source_id) else {
                            *skipped_counts.entry("tasks").or_insert(0) += 1;
                            continue;
                        };
                        let list_id = t
                            .list_source_id
                            .as_deref()
                            .and_then(|lsid| list_map.get(lsid).copied());
                        let (author_uid, _, raw_author) = resolve_author(&t.author_source_id);
                        let assignee_uid = t.assignee_source_id.as_deref().and_then(|asid| {
                            member_mappings
                                .get(asid)
                                .map(|s| s.trim().to_owned())
                                .filter(|s| s != "unmapped" && user_ids.contains_key(s))
                        });
                        let assignee_kind = assignee_uid.as_ref().map(|_| "human");
                        let ts = if t.created_at_ms > 0 { t.created_at_ms } else { now };
                        let norm_status = normalize_task_status(&t.status);
                        let tuid = gen_uid("tsk");
                        conn.execute(
                            "INSERT INTO tasks (
                                task_uid, project_id, list_id, title, description, status,
                                assignee_uid, assignee_kind, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms, version
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10, ?10, 1)",
                            params![
                                tuid,
                                pid,
                                list_id,
                                t.title,
                                t.description,
                                norm_status,
                                assignee_uid,
                                assignee_kind,
                                author_uid,
                                ts
                            ],
                        )?;
                        upsert_item(conn, "task", &t.source_id, &tuid, puid, &raw_author, ts, "")?;
                        target_uid_map.insert(("task".to_owned(), t.source_id.clone()), tuid);
                        *imported_counts.entry("tasks").or_insert(0) += 1;
                        processed_new_items += 1;
                    }
                }

                // 4. Docs
                if !interrupted {
                    for d in bundle_cl
                        .docs
                        .iter()
                        .filter(|d| is_supplement || selected_set.contains(&d.project_source_id))
                    {
                        if let Some(cap) = fail_after_items
                            && processed_new_items >= cap
                        {
                            interrupted = true;
                            break;
                        }
                        if let Some(existing_duid) =
                            target_uid_map.get(&("doc".to_owned(), d.source_id.clone())).cloned()
                        {
                            if strategy == "overwrite_by_source" {
                                let Some((_, puid)) = proj_map.get(&d.project_source_id) else {
                                    *skipped_counts.entry("docs").or_insert(0) += 1;
                                    continue;
                                };
                                let (author_uid, _, raw_author) = resolve_author(&d.author_source_id);
                                let ts = if d.created_at_ms > 0 { d.created_at_ms } else { now };
                                let (doc_id, prev_ver): (i64, i64) = conn.query_row(
                                    "SELECT id, current_version FROM doc_documents WHERE doc_uid = ?1",
                                    params![existing_duid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )?;
                                let new_ver = prev_ver + 1;
                                let primary_buid: String = conn
                                    .query_row(
                                        "SELECT block_uid FROM doc_blocks
                                         WHERE doc_id = ?1 AND deleted_at_version IS NULL
                                         ORDER BY position ASC, id ASC
                                         LIMIT 1",
                                        params![doc_id],
                                        |r| r.get(0),
                                    )
                                    .optional()?
                                    .unwrap_or_else(|| gen_uid("blk"));
                                let order_json = serde_json::json!([primary_buid]).to_string();
                                let content_json =
                                    serde_json::json!([{ "type": "text", "text": d.content }])
                                        .to_string();
                                let block_hash = crate::documents::canonical_block_hash(
                                    "paragraph",
                                    "{}",
                                    &content_json,
                                );
                                conn.execute(
                                    "UPDATE doc_blocks
                                     SET deleted_at_version = ?1
                                     WHERE doc_id = ?2 AND block_uid != ?3 AND deleted_at_version IS NULL",
                                    params![new_ver, doc_id, primary_buid],
                                )?;
                                conn.execute(
                                    "INSERT INTO doc_blocks (
                                        doc_id, block_uid, block_type, attrs_json, content_json,
                                        plain_text, position, content_hash, created_version, updated_version,
                                        deleted_at_version
                                     ) VALUES (?1, ?2, 'paragraph', '{}', ?3, ?4, 0, ?5, ?6, ?6, NULL)
                                     ON CONFLICT(doc_id, block_uid) DO UPDATE SET
                                        block_type = 'paragraph',
                                        attrs_json = '{}',
                                        content_json = excluded.content_json,
                                        plain_text = excluded.plain_text,
                                        position = 0,
                                        content_hash = excluded.content_hash,
                                        updated_version = excluded.updated_version,
                                        deleted_at_version = NULL",
                                    params![
                                        doc_id,
                                        primary_buid,
                                        content_json,
                                        d.content,
                                        block_hash,
                                        new_ver
                                    ],
                                )?;
                                conn.execute(
                                    "UPDATE doc_documents
                                     SET title = ?1, plain_text = ?2, block_order_json = ?3,
                                         updated_by_uid = ?4, updated_at_ms = ?5, deleted_at_ms = NULL,
                                         current_version = ?6
                                     WHERE id = ?7",
                                    params![
                                        d.title,
                                        d.content,
                                        order_json,
                                        author_uid,
                                        ts,
                                        new_ver,
                                        doc_id
                                    ],
                                )?;
                                crate::documents::record_doc_version_tx(
                                    conn,
                                    doc_id,
                                    new_ver,
                                    prev_ver,
                                    &author_uid,
                                    "manual",
                                    None,
                                    false,
                                    ts,
                                )?;
                                upsert_item_with_version(
                                    conn,
                                    "doc",
                                    &d.source_id,
                                    &existing_duid,
                                    puid,
                                    new_ver,
                                    &raw_author,
                                    ts,
                                    "",
                                )?;
                                *imported_counts.entry("docs").or_insert(0) += 1;
                                processed_new_items += 1;
                            } else {
                                *dedup_counts.entry("docs").or_insert(0) += 1;
                            }
                            continue;
                        }
                        let Some(&(pid, ref puid)) = proj_map.get(&d.project_source_id) else {
                            *skipped_counts.entry("docs").or_insert(0) += 1;
                            continue;
                        };
                        let (author_uid, _, raw_author) = resolve_author(&d.author_source_id);
                        let ts = if d.created_at_ms > 0 { d.created_at_ms } else { now };
                        let duid = gen_uid("doc");
                        let buid = gen_uid("blk");
                        let order_json = serde_json::json!([buid]).to_string();
                        let content_json =
                            serde_json::json!([{ "type": "text", "text": d.content }]).to_string();
                        let block_hash = crate::documents::canonical_block_hash(
                            "paragraph",
                            "{}",
                            &content_json,
                        );
                        conn.execute(
                            "INSERT INTO doc_documents (
                                doc_uid, project_id, title, current_version, plain_text,
                                block_order_json, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?6, ?7, ?7)",
                            params![duid, pid, d.title, d.content, order_json, author_uid, ts],
                        )?;
                        let doc_id = conn.last_insert_rowid();
                        conn.execute(
                            "INSERT INTO doc_blocks (
                                doc_id, block_uid, block_type, attrs_json, content_json,
                                plain_text, position, content_hash, created_version, updated_version
                             ) VALUES (?1, ?2, 'paragraph', '{}', ?3, ?4, 0, ?5, 1, 1)",
                            params![doc_id, buid, content_json, d.content, block_hash],
                        )?;
                        crate::documents::record_doc_version_tx(
                            conn,
                            doc_id,
                            1,
                            0,
                            &author_uid,
                            "initial",
                            None,
                            true,
                            ts,
                        )?;
                        upsert_item(conn, "doc", &d.source_id, &duid, puid, &raw_author, ts, "")?;
                        target_uid_map.insert(("doc".to_owned(), d.source_id.clone()), duid);
                        *imported_counts.entry("docs").or_insert(0) += 1;
                        processed_new_items += 1;
                    }
                }

                // 5. Comments
                if !interrupted {
                    for c in bundle_cl
                        .comments
                        .iter()
                        .filter(|c| is_supplement || selected_set.contains(&c.project_source_id))
                    {
                        if let Some(cap) = fail_after_items
                            && processed_new_items >= cap
                        {
                            interrupted = true;
                            break;
                        }
                        if let Some(existing_cuid) = target_uid_map
                            .get(&("comment".to_owned(), c.source_id.clone()))
                            .cloned()
                        {
                            if strategy == "overwrite_by_source" {
                                let Some((_, puid)) = proj_map.get(&c.project_source_id) else {
                                    *skipped_counts.entry("comments").or_insert(0) += 1;
                                    continue;
                                };
                                let (_, _, raw_author) = resolve_author(&c.author_source_id);
                                let ts = if c.created_at_ms > 0 { c.created_at_ms } else { now };
                                conn.execute(
                                    "UPDATE comments
                                     SET body = ?1, updated_at_ms = ?2, deleted_at_ms = NULL
                                     WHERE comment_uid = ?3",
                                    params![c.body, ts, existing_cuid],
                                )?;
                                upsert_item(
                                    conn,
                                    "comment",
                                    &c.source_id,
                                    &existing_cuid,
                                    puid,
                                    &raw_author,
                                    ts,
                                    "",
                                )?;
                                *imported_counts.entry("comments").or_insert(0) += 1;
                                processed_new_items += 1;
                            } else {
                                *dedup_counts.entry("comments").or_insert(0) += 1;
                            }
                            continue;
                        }
                        let Some(&(pid, ref puid)) = proj_map.get(&c.project_source_id) else {
                            *skipped_counts.entry("comments").or_insert(0) += 1;
                            continue;
                        };
                        let res_uid = target_uid_map
                            .get(&(c.target_type.clone(), c.target_source_id.clone()))
                            .cloned()
                            .unwrap_or_else(|| puid.clone());
                        let (author_uid, _, raw_author) = resolve_author(&c.author_source_id);
                        let ts = if c.created_at_ms > 0 { c.created_at_ms } else { now };
                        let cuid = gen_uid("cmt");
                        conn.execute(
                            "INSERT INTO comments (
                                comment_uid, project_id, resource_type, resource_uid, body,
                                author_uid, author_kind, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'human', ?7, ?7)",
                            params![cuid, pid, c.target_type, res_uid, c.body, author_uid, ts],
                        )?;
                        upsert_item(conn, "comment", &c.source_id, &cuid, puid, &raw_author, ts, "")?;
                        target_uid_map.insert(("comment".to_owned(), c.source_id.clone()), cuid);
                        *imported_counts.entry("comments").or_insert(0) += 1;
                        processed_new_items += 1;
                    }
                }

                // 6. Attachments (strictly accessible + content present + checksum & size valid;
                //    atomically persists immutable blob bytes into FileStore blobs_dir)
                if !interrupted {
                    for a in bundle_cl
                        .attachments
                        .iter()
                        .filter(|a| is_supplement || selected_set.contains(&a.project_source_id))
                    {
                        if let Some(cap) = fail_after_items
                            && processed_new_items >= cap
                        {
                            interrupted = true;
                            break;
                        }
                        if !a.accessible {
                            continue;
                        }
                        let Some(ref content) = a.content_utf8 else {
                            continue;
                        };
                        let content_bytes = content.as_bytes();
                        let computed_sha = sha256_hex(content_bytes);
                        if !a.sha256_hex.trim().is_empty()
                            && !computed_sha.eq_ignore_ascii_case(a.sha256_hex.trim())
                        {
                            continue;
                        }
                        if a.size_bytes > 0 && a.size_bytes != content_bytes.len() as u64 {
                            continue;
                        }
                        if target_uid_map.contains_key(&("attachment".to_owned(), a.source_id.clone()))
                        {
                            *dedup_counts.entry("attachments").or_insert(0) += 1;
                            continue;
                        }
                        let Some(&(pid, ref puid)) = proj_map.get(&a.project_source_id) else {
                            *skipped_counts.entry("attachments").or_insert(0) += 1;
                            continue;
                        };
                        let (author_uid, _, raw_author) = resolve_author(&a.author_source_id);
                        let ts = if a.created_at_ms > 0 { a.created_at_ms } else { now };
                        let b3 = blake3::hash(content_bytes).to_hex().to_string();
                        let size = content_bytes.len() as i64;
                        let p1 = &b3[0..2];
                        let p2 = &b3[2..4];
                        let rel_path = format!("{p1}/{p2}/{b3}");
                        let manifest = ChecksumManifest {
                            blake3: b3.clone(),
                            sha256: computed_sha.clone(),
                            size_bytes: content_bytes.len() as u64,
                            algorithm_version: 1,
                        };
                        let manifest_json =
                            serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned());

                        // Atomically publish immutable blob bytes to FileStore blobs/aa/bb/<b3>
                        let blob_parent = file_store.blobs_dir().join(p1).join(p2);
                        let blob_path = blob_parent.join(&b3);
                        if !blob_path.exists() {
                            fs::create_dir_all(&blob_parent).map_err(|e| {
                                TowerMigrationError::Upstream(format!(
                                    "failed creating blob directory: {e}"
                                ))
                            })?;
                            let staging_dir = file_store.staging_dir();
                            fs::create_dir_all(&staging_dir).map_err(|e| {
                                TowerMigrationError::Upstream(format!(
                                    "failed creating staging directory: {e}"
                                ))
                            })?;
                            let tmp_path = staging_dir.join(format!("twm_{}.tmp", gen_uid("stg")));
                            {
                                let mut f = OpenOptions::new()
                                    .write(true)
                                    .create_new(true)
                                    .open(&tmp_path)
                                    .map_err(|e| {
                                        TowerMigrationError::Upstream(format!(
                                            "failed opening staging blob: {e}"
                                        ))
                                    })?;
                                f.write_all(content_bytes).map_err(|e| {
                                    TowerMigrationError::Upstream(format!(
                                        "failed writing staging blob: {e}"
                                    ))
                                })?;
                                f.sync_all().map_err(|e| {
                                    TowerMigrationError::Upstream(format!(
                                        "failed syncing staging blob: {e}"
                                    ))
                                })?;
                            }
                            if !blob_path.exists() {
                                fs::rename(&tmp_path, &blob_path).map_err(|e| {
                                    let _ = fs::remove_file(&tmp_path);
                                    TowerMigrationError::Upstream(format!(
                                        "failed publishing immutable blob: {e}"
                                    ))
                                })?;
                                if let Ok(meta) = fs::metadata(&blob_path) {
                                    let mut perms = meta.permissions();
                                    perms.set_readonly(true);
                                    let _ = fs::set_permissions(&blob_path, perms);
                                }
                                let man_parent = file_store.manifests_dir().join(p1).join(p2);
                                if fs::create_dir_all(&man_parent).is_ok() {
                                    let man_tmp =
                                        staging_dir.join(format!("man_{}.tmp", gen_uid("m")));
                                    if let Ok(mut mf) = OpenOptions::new()
                                        .write(true)
                                        .create_new(true)
                                        .open(&man_tmp)
                                    {
                                        let _ = mf.write_all(manifest_json.as_bytes());
                                        let _ = mf.sync_all();
                                        drop(mf);
                                        let man_path =
                                            man_parent.join(format!("{b3}.manifest.json"));
                                        let _ = fs::rename(&man_tmp, &man_path);
                                    }
                                }
                            } else {
                                let _ = fs::remove_file(&tmp_path);
                            }
                        }

                        conn.execute(
                            "INSERT OR IGNORE INTO file_blobs (blake3_hex, sha256_hex, size_bytes, rel_path, manifest_json, created_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![b3, computed_sha, size, rel_path, manifest_json, ts],
                        )?;
                        let blob_id: i64 = conn.query_row(
                            "SELECT id FROM file_blobs WHERE blake3_hex = ?1",
                            params![b3],
                            |r| r.get(0),
                        )?;
                        let fuid = gen_uid("fil");
                        let vuid = gen_uid("fv");
                        conn.execute(
                            "INSERT INTO files (
                                file_uid, project_id, name, current_version, current_version_uid,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?5, ?6, ?6)",
                            params![fuid, pid, a.file_name, vuid, author_uid, ts],
                        )?;
                        let file_id = conn.last_insert_rowid();
                        let mime = if a.mime_type.trim().is_empty() {
                            "application/octet-stream"
                        } else {
                            a.mime_type.trim()
                        };
                        conn.execute(
                            "INSERT INTO file_versions (
                                version_uid, file_id, version_no, blob_id, original_name,
                                declared_mime, detected_mime, size_bytes, blake3_hex, sha256_hex,
                                storage_status, parse_status, uploaded_by_uid, created_at_ms
                             ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?7, ?8, 'stored', 'ok', ?9, ?10)",
                            params![
                                vuid,
                                file_id,
                                blob_id,
                                a.file_name,
                                mime,
                                size,
                                b3,
                                computed_sha,
                                author_uid,
                                ts
                            ],
                        )?;
                        upsert_item(
                            conn,
                            "attachment",
                            &a.source_id,
                            &fuid,
                            puid,
                            &raw_author,
                            ts,
                            &computed_sha,
                        )?;
                        target_uid_map.insert(("attachment".to_owned(), a.source_id.clone()), fuid.clone());
                        file_checksums.push(FileChecksumEntry {
                            source_id: a.source_id.clone(),
                            target_file_uid: fuid,
                            file_name: a.file_name.clone(),
                            sha256_hex: computed_sha,
                            size_bytes: size as u64,
                        });
                        *imported_counts.entry("attachments").or_insert(0) += 1;
                        processed_new_items += 1;
                    }
                }

                // 7. Tables
                if !interrupted {
                    for tb in bundle_cl
                        .tables
                        .iter()
                        .filter(|tb| is_supplement || selected_set.contains(&tb.project_source_id))
                    {
                        if let Some(cap) = fail_after_items
                            && processed_new_items >= cap
                        {
                            interrupted = true;
                            break;
                        }
                        if target_uid_map.contains_key(&("table".to_owned(), tb.source_id.clone())) {
                            *dedup_counts.entry("tables").or_insert(0) += 1;
                            continue;
                        }
                        let Some(&(pid, ref puid)) = proj_map.get(&tb.project_source_id) else {
                            *skipped_counts.entry("tables").or_insert(0) += 1;
                            continue;
                        };
                        let (author_uid, _, raw_author) = resolve_author(&tb.author_source_id);
                        let ts = if tb.created_at_ms > 0 { tb.created_at_ms } else { now };
                        let tbuid = gen_uid("tbl");
                        conn.execute(
                            "INSERT INTO tbl_tables (
                                table_uid, project_id, name, description, primary_field_uid,
                                schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, '', '', 1, 0, ?4, ?4, ?5, ?5)",
                            params![tbuid, pid, tb.name, author_uid, ts],
                        )?;
                        let table_id = conn.last_insert_rowid();
                        let mut col_uids: HashMap<String, String> = HashMap::new();
                        let mut tbl_field_ids: HashMap<String, i64> = HashMap::new();
                        let mut primary_fuid = String::new();
                        let cols = if tb.columns.is_empty() {
                            vec!["Name".to_owned()]
                        } else {
                            tb.columns.clone()
                        };
                        for (idx, col) in cols.iter().enumerate() {
                            let fuid = gen_uid("fld");
                            if idx == 0 {
                                primary_fuid = fuid.clone();
                            }
                            conn.execute(
                                "INSERT INTO tbl_fields (
                                    field_uid, table_id, name, field_type, position, is_primary,
                                    created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, 'text', ?4, ?5, ?6, ?6)",
                                params![
                                    fuid,
                                    table_id,
                                    col,
                                    idx as i64,
                                    if idx == 0 { 1 } else { 0 },
                                    ts
                                ],
                            )?;
                            tbl_field_ids.insert(fuid.clone(), conn.last_insert_rowid());
                            col_uids.insert(col.clone(), fuid);
                        }
                        conn.execute(
                            "UPDATE tbl_tables SET primary_field_uid = ?1 WHERE id = ?2",
                            params![primary_fuid, table_id],
                        )?;
                        let tbl_fields = crate::tables::load_fields_for_table(conn, table_id)
                            .map_err(|e| {
                                DbError::Sqlite(rusqlite::Error::ToSqlConversionFailure(Box::new(
                                    e,
                                )))
                            })?;
                        for (ridx, row_vals) in tb.rows.iter().enumerate() {
                            let mut mapped_vals = serde_json::Map::new();
                            for (k, v) in row_vals {
                                if let Some(fuid) = col_uids.get(k) {
                                    mapped_vals.insert(fuid.clone(), serde_json::Value::String(v.clone()));
                                }
                            }
                            let ruid = gen_uid("rec");
                            let vjson = serde_json::to_string(&mapped_vals)
                                .unwrap_or_else(|_| "{}".to_owned());
                            conn.execute(
                                "INSERT INTO tbl_records (
                                    record_uid, table_id, version, position, values_json,
                                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6)",
                                params![ruid, table_id, ridx as i64, vjson, author_uid, ts],
                            )?;
                            let rec_id = conn.last_insert_rowid();
                            crate::table_fields::sync_record_typed_indexes_v2(
                                conn,
                                table_id,
                                rec_id,
                                &tbl_fields,
                                &tbl_field_ids,
                                &mapped_vals,
                            )
                            .map_err(|e| {
                                DbError::Sqlite(rusqlite::Error::ToSqlConversionFailure(Box::new(
                                    e,
                                )))
                            })?;
                        }
                        upsert_item(conn, "table", &tb.source_id, &tbuid, puid, &raw_author, ts, "")?;
                        target_uid_map.insert(("table".to_owned(), tb.source_id.clone()), tbuid);
                        *imported_counts.entry("tables").or_insert(0) += 1;
                        processed_new_items += 1;
                    }
                }

                // Collect cumulative file checksums for this batch
                {
                    let mut c_stmt = conn.prepare(
                        "SELECT i.source_id, i.target_uid, f.name, i.checksum, COALESCE(v.size_bytes, 0)
                         FROM tower_migration_items i
                         JOIN files f ON f.file_uid = i.target_uid
                         LEFT JOIN file_versions v ON v.version_uid = f.current_version_uid
                         WHERE i.batch_uid = ?1 AND i.source_type = 'attachment' AND i.status = 'imported'",
                    )?;
                    let rows = c_stmt.query_map(params![buid], |r| {
                        Ok(FileChecksumEntry {
                            source_id: r.get(0)?,
                            target_file_uid: r.get(1)?,
                            file_name: r.get(2)?,
                            sha256_hex: r.get(3)?,
                            size_bytes: r.get::<_, i64>(4)? as u64,
                        })
                    })?;
                    file_checksums = rows.collect::<Result<Vec<_>, _>>()?;
                }

                // Collect cumulative imported counts per category in this batch
                let mut batch_cat_imported: HashMap<String, usize> = HashMap::new();
                {
                    let mut cnt_stmt = conn.prepare(
                        "SELECT source_type, COUNT(1)
                         FROM tower_migration_items
                         WHERE batch_uid = ?1 AND status = 'imported'
                         GROUP BY source_type",
                    )?;
                    let rows = cnt_stmt.query_map(params![buid], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
                    })?;
                    for row in rows {
                        let (st, cnt) = row?;
                        let cat = match st.as_str() {
                            "project" => "projects",
                            "list" => "lists",
                            "task" => "tasks",
                            "doc" => "docs",
                            "comment" => "comments",
                            "attachment" => "attachments",
                            "table" => "tables",
                            other => other,
                        };
                        batch_cat_imported.insert(cat.to_owned(), cnt);
                    }
                }

                // Compute remaining missing manifest cumulatively across ALL categories
                let mut remaining_missing: Vec<MissingManifestItem> = Vec::new();
                for m in &dry_run_cl.missing_manifest {
                    let st = match m.category.as_str() {
                        "projects" => "project",
                        "lists" => "list",
                        "tasks" => "task",
                        "docs" => "doc",
                        "comments" => "comment",
                        "attachments" => "attachment",
                        "tables" => "table",
                        other => other,
                    };
                    if let Some(ref sid) = m.source_id {
                        if target_uid_map.contains_key(&(st.to_owned(), sid.clone())) {
                            continue;
                        }
                    } else {
                        let cat_summary = dry_run_cl
                            .categories
                            .iter()
                            .find(|c| c.category == m.category);
                        let expected_additional = cat_summary
                            .map(|c| c.missing_or_restricted_count)
                            .unwrap_or(1)
                            .max(1);
                        let planned_base = cat_summary.map(|c| c.will_write_count).unwrap_or(0);
                        let cumulative_imported =
                            batch_cat_imported.get(&m.category).copied().unwrap_or(0);
                        let supplemented_so_far = cumulative_imported.saturating_sub(planned_base);
                        if supplemented_so_far >= expected_additional {
                            continue;
                        }
                    }
                    remaining_missing.push(m.clone());
                }

                let missing_by_cat = |cat: &str| -> usize {
                    let cat_summary = dry_run_cl.categories.iter().find(|c| c.category == cat);
                    let base_missing = cat_summary
                        .map(|c| c.missing_or_restricted_count)
                        .unwrap_or(0);
                    if !is_supplement && batch_cat_imported.get(cat).copied().unwrap_or(0) == 0 {
                        return base_missing;
                    }
                    let item_missing = remaining_missing
                        .iter()
                        .filter(|m| m.category == cat && m.source_id.is_some())
                        .count();
                    let has_cat_restriction = remaining_missing
                        .iter()
                        .any(|m| m.category == cat && m.source_id.is_none());
                    if has_cat_restriction {
                        let planned_base = cat_summary.map(|c| c.will_write_count).unwrap_or(0);
                        let cum = batch_cat_imported.get(cat).copied().unwrap_or(0);
                        let supplemented = cum.saturating_sub(planned_base);
                        base_missing.saturating_sub(supplemented).max(item_missing)
                    } else {
                        item_missing
                    }
                };

                let categories = [
                    "projects",
                    "tasks",
                    "lists",
                    "docs",
                    "members",
                    "comments",
                    "attachments",
                    "tables",
                ]
                .iter()
                .map(|&cat| CategoryMigrationResult {
                    category: cat.to_owned(),
                    imported_count: *imported_counts.get(cat).unwrap_or(&0),
                    deduplicated_count: *dedup_counts.get(cat).unwrap_or(&0),
                    skipped_count: *skipped_counts.get(cat).unwrap_or(&0),
                    missing_or_restricted_count: missing_by_cat(cat),
                })
                .collect::<Vec<_>>();

                let total_imported_in_batch: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tower_migration_items WHERE batch_uid = ?1 AND status = 'imported'",
                    params![buid],
                    |r| r.get(0),
                )?;
                let total_planned: usize = dry_run_cl
                    .categories
                    .iter()
                    .filter(|c| c.category != "members")
                    .map(|c| c.will_write_count)
                    .sum();

                let batch_status = if interrupted { "partial" } else { "completed" };
                let headline = match (loc.as_str(), interrupted, is_supplement) {
                    ("en", true, _) => format!(
                        "Tower migration paused at checkpoint ({total_imported_in_batch} items imported); safe to resume without duplicates."
                    ),
                    ("en", false, true) => format!(
                        "Local supplement completed ({total_imported_in_batch} total imported items; 0 passwords imported)."
                    ),
                    ("en", false, false) => format!(
                        "Tower migration completed ({total_imported_in_batch} items imported; 0 passwords imported)."
                    ),
                    (_, true, _) => format!(
                        "Tower 迁移在断点暂停（已导入 {total_imported_in_batch} 项），可安全断点续传且不产生重复对象。"
                    ),
                    (_, false, true) => format!(
                        "本地文件补录完成（批次累计导入 {total_imported_in_batch} 项；未迁入任何账户密码）。"
                    ),
                    (_, false, false) => format!(
                        "Tower 迁移完成（共导入 {total_imported_in_batch} 项；未迁入任何账户密码）。"
                    ),
                };

                let report = TowerMigrationReport {
                    batch_uid: buid.clone(),
                    status: batch_status.to_owned(),
                    locale: loc.clone(),
                    headline,
                    complete_migration_possible: remaining_missing.is_empty(),
                    passwords_imported: 0,
                    checkpoint_index: total_imported_in_batch as usize,
                    total_planned_items: total_planned,
                    categories,
                    file_checksums,
                    missing_manifest: remaining_missing,
                    generated_at_ms: now,
                };

                let rjson = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
                conn.execute(
                    "UPDATE tower_migration_batches
                     SET status = ?1, report_json = ?2, checkpoint_index = ?3, updated_at_ms = ?4
                     WHERE batch_uid = ?5",
                    params![batch_status, rjson, total_imported_in_batch, now, buid],
                )?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, ?3, 'allowed', ?4, ?5)",
                    params![
                        gen_uid("req"),
                        actor,
                        if is_supplement {
                            "tower.migration_supplement"
                        } else if interrupted {
                            "tower.migration_partial"
                        } else {
                            "tower.migration_committed"
                        },
                        format!("batch_uid={buid},imported={total_imported_in_batch}"),
                        now.to_string()
                    ],
                )?;

                Ok(report)
                })())
            })
            .await?;

        report
    }

    /// Roll back a Tower migration batch: reverts untouched imported items while strictly
    /// preserving any item modified manually after import (and its parent project/list),
    /// reporting preserved items in `preserved_manual_edits`.
    pub async fn rollback_batch(
        &self,
        actor_uid: &str,
        batch_uid: &str,
        input: TowerRollbackInput,
    ) -> Result<TowerRollbackReport, TowerMigrationError> {
        let locale = normalize_locale(input.locale.as_deref());
        let buid = batch_uid.to_owned();
        let actor = actor_uid.to_owned();

        let report = self
            .pool
            .write(move |conn| {
                let exists: bool = conn.query_row(
                    "SELECT COUNT(1) > 0 FROM tower_migration_batches WHERE batch_uid = ?1",
                    params![buid],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
                }

                let now = now_ms();
                let mut stmt = conn.prepare(
                    "SELECT id, source_type, source_id, target_uid, target_project_uid,
                            imported_version, source_created_at_ms
                     FROM tower_migration_items
                     WHERE batch_uid = ?1 AND status = 'imported'",
                )?;
                #[allow(clippy::type_complexity)]
                let items: Vec<(i64, String, String, String, String, i64, i64)> = stmt
                    .query_map(params![buid], |r| {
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

                // Process in reverse dependency order so child manual edits protect parent projects
                let rank = |st: &str| -> u8 {
                    match st {
                        "comment" => 0,
                        "attachment" => 1,
                        "table" => 2,
                        "doc" => 3,
                        "task" => 4,
                        "list" => 5,
                        "project" => 6,
                        _ => 7,
                    }
                };
                let mut sorted = items;
                sorted.sort_by_key(|it| rank(&it.1));

                let mut preserved_projects: HashSet<String> = HashSet::new();
                let mut preserved_list_ids: HashSet<i64> = HashSet::new();
                let mut preserved_manual_edits: Vec<PreservedManualEdit> = Vec::new();
                let mut rolled_back_count = 0usize;

                for (item_id, st, sid, tuid, tpuid, imp_ver, imp_ts) in sorted {
                    let modified_reason: Option<String> = match st.as_str() {
                        "task" => {
                            let row: Option<(i64, i64, Option<i64>)> = conn
                                .query_row(
                                    "SELECT version, updated_at_ms, list_id FROM tasks WHERE task_uid = ?1 AND deleted_at_ms IS NULL",
                                    params![tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                )
                                .optional()?;
                            match row {
                                Some((ver, upd, list_id)) if ver > imp_ver || upd > imp_ts => {
                                    if let Some(lid) = list_id {
                                        preserved_list_ids.insert(lid);
                                    }
                                    Some(format!(
                                        "task manually modified after import (version={ver}, updated_at_ms={upd})"
                                    ))
                                }
                                _ => None,
                            }
                        }
                        "doc" => {
                            let row: Option<(i64, i64)> = conn
                                .query_row(
                                    "SELECT current_version, updated_at_ms FROM doc_documents WHERE doc_uid = ?1 AND deleted_at_ms IS NULL",
                                    params![tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            match row {
                                Some((ver, upd)) if ver > imp_ver || upd > imp_ts => Some(format!(
                                    "document manually modified after import (version={ver}, updated_at_ms={upd})"
                                )),
                                _ => None,
                            }
                        }
                        "comment" => {
                            let row: Option<(Option<i64>, i64)> = conn
                                .query_row(
                                    "SELECT edited_at_ms, updated_at_ms FROM comments WHERE comment_uid = ?1 AND deleted_at_ms IS NULL",
                                    params![tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            match row {
                                Some((edited, upd)) if edited.is_some() || upd > imp_ts => {
                                    Some("comment manually edited after import".to_owned())
                                }
                                _ => None,
                            }
                        }
                        "attachment" => {
                            let row: Option<(i64, i64)> = conn
                                .query_row(
                                    "SELECT current_version, updated_at_ms FROM files WHERE file_uid = ?1 AND deleted_at_ms IS NULL",
                                    params![tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            match row {
                                Some((ver, upd)) if ver > imp_ver || upd > imp_ts => Some(format!(
                                    "attachment manually updated after import (version={ver})"
                                )),
                                _ => None,
                            }
                        }
                        "table" => {
                            let row: Option<(i64, i64, i64)> = conn
                                .query_row(
                                    "SELECT id, schema_version, updated_at_ms FROM tbl_tables WHERE table_uid = ?1 AND deleted_at_ms IS NULL",
                                    params![tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                )
                                .optional()?;
                            match row {
                                Some((tid, ver, upd)) => {
                                    let rec_mod: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM tbl_records WHERE table_id = ?1 AND (version > 1 OR updated_at_ms > ?2)",
                                        params![tid, imp_ts],
                                        |r| r.get(0),
                                    )?;
                                    if ver > imp_ver || upd > imp_ts || rec_mod {
                                        Some("table or records manually modified after import".to_owned())
                                    } else {
                                        None
                                    }
                                }
                                None => None,
                            }
                        }
                        "list" => {
                            let row: Option<(i64, i64)> = conn
                                .query_row(
                                    "SELECT id, updated_at_ms FROM task_lists WHERE list_uid = ?1 AND deleted_at_ms IS NULL",
                                    params![tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            match row {
                                Some((lid, upd)) => {
                                    let has_external_tasks: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM tasks
                                         WHERE list_id = ?1 AND deleted_at_ms IS NULL
                                           AND task_uid NOT IN (
                                               SELECT target_uid FROM tower_migration_items
                                               WHERE batch_uid = ?2 AND source_type = 'task'
                                           )",
                                        params![lid, buid],
                                        |r| r.get(0),
                                    )?;
                                    if upd > imp_ts || preserved_list_ids.contains(&lid) {
                                        Some(
                                            "task list modified or owns manually edited tasks"
                                                .to_owned(),
                                        )
                                    } else if has_external_tasks {
                                        Some(
                                            "task list owns non-batch child tasks created after import"
                                                .to_owned(),
                                        )
                                    } else {
                                        None
                                    }
                                }
                                None => None,
                            }
                        }
                        "project" => {
                            if preserved_projects.contains(&tuid) {
                                Some("project owns manually modified child items".to_owned())
                            } else {
                                let pid_opt: Option<i64> = conn
                                    .query_row(
                                        "SELECT id FROM projects WHERE project_uid = ?1 AND status != 'deleted'",
                                        params![tuid],
                                        |r| r.get(0),
                                    )
                                    .optional()?;
                                if let Some(pid) = pid_opt {
                                    let has_ext_tasks: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM tasks
                                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                                           AND task_uid NOT IN (
                                               SELECT target_uid FROM tower_migration_items
                                               WHERE batch_uid = ?2 AND source_type = 'task'
                                           )",
                                        params![pid, buid],
                                        |r| r.get(0),
                                    )?;
                                    let has_ext_docs: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM doc_documents
                                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                                           AND doc_uid NOT IN (
                                               SELECT target_uid FROM tower_migration_items
                                               WHERE batch_uid = ?2 AND source_type = 'doc'
                                           )",
                                        params![pid, buid],
                                        |r| r.get(0),
                                    )?;
                                    let has_ext_comments: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM comments
                                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                                           AND comment_uid NOT IN (
                                               SELECT target_uid FROM tower_migration_items
                                               WHERE batch_uid = ?2 AND source_type = 'comment'
                                           )",
                                        params![pid, buid],
                                        |r| r.get(0),
                                    )?;
                                    let has_ext_files: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM files
                                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                                           AND file_uid NOT IN (
                                               SELECT target_uid FROM tower_migration_items
                                               WHERE batch_uid = ?2 AND source_type = 'attachment'
                                           )",
                                        params![pid, buid],
                                        |r| r.get(0),
                                    )?;
                                    let has_ext_tables: bool = conn.query_row(
                                        "SELECT COUNT(1) > 0 FROM tbl_tables
                                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                                           AND table_uid NOT IN (
                                               SELECT target_uid FROM tower_migration_items
                                               WHERE batch_uid = ?2 AND source_type = 'table'
                                           )",
                                        params![pid, buid],
                                        |r| r.get(0),
                                    )?;
                                    if has_ext_tasks
                                        || has_ext_docs
                                        || has_ext_comments
                                        || has_ext_files
                                        || has_ext_tables
                                    {
                                        Some(
                                            "project owns non-batch child items created after import"
                                                .to_owned(),
                                        )
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            }
                        }
                        _ => None,
                    };

                    if let Some(reason) = modified_reason {
                        preserved_projects.insert(tpuid.clone());
                        conn.execute(
                            "UPDATE tower_migration_items
                             SET status = 'conflict_preserved', error_reason = ?1
                             WHERE id = ?2",
                            params![reason, item_id],
                        )?;
                        preserved_manual_edits.push(PreservedManualEdit {
                            source_type: st,
                            source_id: sid,
                            target_uid: tuid,
                            reason,
                        });
                        continue;
                    }

                    // Untouched item -> soft-delete cleanly
                    match st.as_str() {
                        "comment" => {
                            conn.execute(
                                "UPDATE comments SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE comment_uid = ?2",
                                params![now, tuid],
                            )?;
                        }
                        "attachment" => {
                            conn.execute(
                                "UPDATE files SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE file_uid = ?2",
                                params![now, tuid],
                            )?;
                        }
                        "table" => {
                            conn.execute(
                                "UPDATE tbl_tables SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE table_uid = ?2",
                                params![now, tuid],
                            )?;
                        }
                        "doc" => {
                            conn.execute(
                                "UPDATE doc_documents SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE doc_uid = ?2",
                                params![now, tuid],
                            )?;
                        }
                        "task" => {
                            conn.execute(
                                "UPDATE tasks SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE task_uid = ?2",
                                params![now, tuid],
                            )?;
                        }
                        "list" => {
                            conn.execute(
                                "UPDATE task_lists SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE list_uid = ?2",
                                params![now, tuid],
                            )?;
                        }
                        "project" => {
                            conn.execute(
                                "UPDATE projects SET status = 'deleted' WHERE project_uid = ?1",
                                params![tuid],
                            )?;
                        }
                        _ => {}
                    }
                    conn.execute(
                        "UPDATE tower_migration_items SET status = 'rolled_back' WHERE id = ?1",
                        params![item_id],
                    )?;
                    rolled_back_count += 1;
                }

                let version_tag = gen_uid("rbv");
                let headline = if locale == "en" {
                    format!(
                        "Batch rollback finished: {rolled_back_count} untouched items reverted, {} manually edited items preserved.",
                        preserved_manual_edits.len()
                    )
                } else {
                    format!(
                        "迁移批次撤回完成：已撤回 {rolled_back_count} 项未修改导入对象，保留 {} 项人工修改对象。",
                        preserved_manual_edits.len()
                    )
                };

                conn.execute(
                    "UPDATE tower_migration_batches SET status = 'rolled_back', updated_at_ms = ?1 WHERE batch_uid = ?2",
                    params![now, buid],
                )?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'tower.migration_rolled_back', 'allowed', ?3, ?4)",
                    params![
                        gen_uid("req"),
                        actor,
                        format!(
                            "batch_uid={buid},reverted={rolled_back_count},preserved={},version={version_tag}",
                            preserved_manual_edits.len()
                        ),
                        now.to_string()
                    ],
                )?;

                Ok(TowerRollbackReport {
                    batch_uid: buid,
                    status: "rolled_back".to_owned(),
                    locale,
                    headline,
                    rolled_back_count,
                    preserved_manual_edits,
                    rollback_version_tag: version_tag,
                    generated_at_ms: now,
                })
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    TowerMigrationError::NotFound("tower migration batch not found".to_owned())
                }
                other => TowerMigrationError::Db(other),
            })?;

        Ok(report)
    }
}

fn normalize_locale(raw: Option<&str>) -> String {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("en") | Some("en-us") | Some("en-gb") => "en".to_owned(),
        _ => "zh-CN".to_owned(),
    }
}

fn normalize_task_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "in_progress" | "doing" | "working" => "in_progress",
        "blocked" => "blocked",
        "done" | "completed" | "closed" => "done",
        _ => "todo",
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Strictly strip any password or secret fields from imported Tower member records before storage.
fn sanitize_bundle_secrets(bundle: &mut TowerExportBundle) {
    for m in &mut bundle.members {
        m.password_hash = None;
    }
}

fn build_inventory_report(
    batch_uid: &str,
    channel: &str,
    connection_uid: Option<String>,
    bundle: &TowerExportBundle,
    now: i64,
) -> TowerInventoryReport {
    let counts: [(&str, usize); 8] = [
        ("projects", bundle.projects.len()),
        ("tasks", bundle.tasks.len()),
        ("lists", bundle.lists.len()),
        ("docs", bundle.docs.len()),
        ("members", bundle.members.len()),
        ("comments", bundle.comments.len()),
        ("attachments", bundle.attachments.len()),
        ("tables", bundle.tables.len()),
    ];

    let mut categories = Vec::with_capacity(8);
    let mut missing_categories = Vec::new();
    for (cat, count) in counts {
        let restriction = bundle.category_restrictions.get(cat);
        let readable = restriction.map(|r| r.readable).unwrap_or(true);
        let mut restricted_count = restriction.map(|r| r.restricted_count).unwrap_or(0);
        let mut inaccessible_reason = restriction.and_then(|r| r.reason.clone());

        if cat == "attachments" {
            let unacc = bundle.attachments.iter().filter(|a| !a.accessible).count();
            if unacc > restricted_count {
                restricted_count = unacc;
            }
            if unacc > 0 && inaccessible_reason.is_none() {
                inaccessible_reason = Some("some attachments are restricted at source".to_owned());
            }
        }

        let requires_local_supplement = !readable || restricted_count > 0;
        if requires_local_supplement {
            missing_categories.push(cat.to_owned());
        }

        categories.push(CategoryInventoryReport {
            category: cat.to_owned(),
            readable,
            count,
            restricted_count,
            inaccessible_reason,
            requires_local_supplement,
        });
    }

    TowerInventoryReport {
        batch_uid: batch_uid.to_owned(),
        channel: channel.to_owned(),
        connection_uid,
        complete_migration_possible: missing_categories.is_empty(),
        categories,
        missing_categories,
        generated_at_ms: now,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> String {
    let mut buf = [0u8; 8];
    let _ = crate::fill_random(&mut buf);
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}-{hex}")
}
