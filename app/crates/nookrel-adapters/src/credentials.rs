//! Per-channel Agent tokens (one-time reveal, hash-only storage, channel isolation,
//! emergency revocation) and external master-key AES-256-GCM envelope encryption for
//! provider secrets with versioned key rotation (T024).

use crate::db::{DbError, DbPool};
use nookrel_domain::sha256_b64url;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CredentialError {
    #[error("invalid or unknown token")]
    InvalidToken,
    #[error("token has been revoked")]
    TokenRevoked,
    #[error("token has expired")]
    TokenExpired,
    #[error("token channel mismatch: expected {expected}, got {actual}")]
    ChannelMismatch { expected: String, actual: String },
    #[error("missing external master key version {0}")]
    MissingMasterKey(u32),
    #[error("secret not found: {0}")]
    SecretNotFound(String),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for CredentialError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenChannel {
    Rest,
    Mcp,
}

impl TokenChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rest => "rest",
            Self::Mcp => "mcp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedAgentToken {
    pub token_uid: String,
    /// Shown ONCE upon issuance; never persisted in plaintext.
    pub raw_token_once: String,
    pub fingerprint: String,
    pub channel: TokenChannel,
    pub project_uid: Option<String>,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTokenSummary {
    pub token_uid: String,
    pub channel: String,
    pub project_uid: Option<String>,
    pub fingerprint: String,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAgentToken {
    pub token_uid: String,
    pub agent_id: i64,
    pub channel: TokenChannel,
    pub project_uid: Option<String>,
}

/// External master key ring (held in memory from restricted host key files, NEVER stored in SQLite).
#[derive(Clone)]
pub struct MasterKeyRing {
    active_version: u32,
    keys: BTreeMap<u32, [u8; 32]>,
}

impl MasterKeyRing {
    pub fn new(active_version: u32, initial_key: [u8; 32]) -> Self {
        let mut keys = BTreeMap::new();
        keys.insert(active_version, initial_key);
        Self {
            active_version,
            keys,
        }
    }

    pub fn add_key(&mut self, version: u32, key: [u8; 32], make_active: bool) {
        self.keys.insert(version, key);
        if make_active {
            self.active_version = version;
        }
    }

    pub fn remove_key(&mut self, version: u32) {
        self.keys.remove(&version);
    }

    pub fn active_version(&self) -> u32 {
        self.active_version
    }

    pub fn get(&self, version: u32) -> Result<&[u8; 32], CredentialError> {
        self.keys
            .get(&version)
            .ok_or(CredentialError::MissingMasterKey(version))
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn decode_hex(s: &str) -> Result<Vec<u8>, CredentialError> {
    if !s.len().is_multiple_of(2) {
        return Err(CredentialError::Crypto("odd hex length".to_owned()));
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let b = u8::from_str_radix(&s[i..i + 2], 16)
            .map_err(|e| CredentialError::Crypto(e.to_string()))?;
        out.push(b);
    }
    Ok(out)
}

fn random_bytes(len: usize) -> Result<Vec<u8>, CredentialError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| CredentialError::Crypto(e.to_string()))?;
    Ok(buf)
}

fn aead_seal(
    key_bytes: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<String, CredentialError> {
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| CredentialError::Crypto("invalid key".to_owned()))?;
    let key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes).map_err(|e| CredentialError::Crypto(e.to_string()))?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plaintext.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::from(aad), &mut in_out)
        .map_err(|_| CredentialError::Crypto("seal failed".to_owned()))?;
    let mut combined = Vec::with_capacity(12 + in_out.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&in_out);
    Ok(encode_hex(&combined))
}

fn aead_open(key_bytes: &[u8; 32], aad: &[u8], hex_blob: &str) -> Result<Vec<u8>, CredentialError> {
    let combined = decode_hex(hex_blob)?;
    if combined.len() < 12 + 16 {
        return Err(CredentialError::Crypto("ciphertext truncated".to_owned()));
    }
    let nonce_bytes: [u8; 12] = combined[..12]
        .try_into()
        .map_err(|_| CredentialError::Crypto("bad nonce".to_owned()))?;
    let mut ct = combined[12..].to_vec();
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| CredentialError::Crypto("invalid key".to_owned()))?;
    let key = LessSafeKey::new(unbound);
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(aad),
            &mut ct,
        )
        .map_err(|_| CredentialError::Crypto("decrypt failed".to_owned()))?;
    Ok(plain.to_vec())
}

fn fingerprint_of(raw: &str) -> String {
    let digest = sha256_b64url(raw.as_bytes());
    format!("sha256:{}", &digest[..12])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSecretSummary {
    pub secret_uid: String,
    pub provider_name: String,
    pub key_version: u32,
    pub fingerprint: String,
}

#[derive(Clone)]
pub struct CredentialService {
    pool: Arc<DbPool>,
}

impl CredentialService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Issue a channel-bound Agent token. Raw secret is returned ONCE; DB stores only hash & fingerprint.
    pub async fn issue_agent_token(
        &self,
        agent_id: i64,
        channel: TokenChannel,
        project_uid: Option<&str>,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<IssuedAgentToken, CredentialError> {
        let token_uid = format!("atok-{}", encode_hex(&random_bytes(10)?));
        let raw_token = format!(
            "nka_{}_{}",
            channel.as_str(),
            encode_hex(&random_bytes(24)?)
        );
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let fp = fingerprint_of(&raw_token);
        let expires_at_ms = now_ms + ttl_ms.max(1_000);

        let tuid = token_uid.clone();
        let ch = channel.as_str().to_owned();
        let puid = project_uid.map(str::to_owned);
        let fp_db = fp.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO agent_tokens (
                        token_uid, agent_id, channel, project_uid, token_fingerprint,
                        token_hash, expires_at_ms, revoked_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)",
                    params![
                        tuid,
                        agent_id,
                        ch,
                        puid,
                        fp_db,
                        token_hash,
                        expires_at_ms,
                        now_ms
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(IssuedAgentToken {
            token_uid,
            raw_token_once: raw_token,
            fingerprint: fp,
            channel,
            project_uid: project_uid.map(str::to_owned),
            expires_at_ms,
        })
    }

    /// Re-read issued tokens: returns ONLY fingerprints and metadata, never raw secrets.
    pub async fn list_agent_tokens(
        &self,
        agent_id: i64,
    ) -> Result<Vec<AgentTokenSummary>, CredentialError> {
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT token_uid, channel, project_uid, token_fingerprint, expires_at_ms, revoked_at_ms
                     FROM agent_tokens WHERE agent_id = ?1 ORDER BY created_at_ms ASC",
                )?;
                let mapped = stmt.query_map([agent_id], |r| {
                    Ok(AgentTokenSummary {
                        token_uid: r.get(0)?,
                        channel: r.get(1)?,
                        project_uid: r.get(2)?,
                        fingerprint: r.get(3)?,
                        expires_at_ms: r.get(4)?,
                        revoked_at_ms: r.get(5)?,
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

    /// Verify an Agent token for a specific channel (strictly prevents REST/MCP channel cross-use).
    pub async fn verify_agent_token(
        &self,
        raw_token: &str,
        required_channel: TokenChannel,
        now_ms: i64,
    ) -> Result<VerifiedAgentToken, CredentialError> {
        let hash = sha256_b64url(raw_token.trim().as_bytes());
        struct Row {
            token_uid: String,
            agent_id: i64,
            channel: String,
            project_uid: Option<String>,
            expires_at_ms: i64,
            revoked_at_ms: Option<i64>,
            agent_status: String,
            needs_owner_reconfirmation: i64,
            rest_enabled: i64,
            mcp_enabled: i64,
        }
        let row: Option<Row> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT t.token_uid, t.agent_id, t.channel, t.project_uid,
                            t.expires_at_ms, t.revoked_at_ms, a.status,
                            a.needs_owner_reconfirmation, a.rest_enabled, a.mcp_enabled
                     FROM agent_tokens t
                     JOIN agents a ON a.id = t.agent_id
                     WHERE t.token_hash = ?1",
                    [hash],
                    |r| {
                        Ok(Row {
                            token_uid: r.get(0)?,
                            agent_id: r.get(1)?,
                            channel: r.get(2)?,
                            project_uid: r.get(3)?,
                            expires_at_ms: r.get(4)?,
                            revoked_at_ms: r.get(5)?,
                            agent_status: r.get(6)?,
                            needs_owner_reconfirmation: r.get(7)?,
                            rest_enabled: r.get(8)?,
                            mcp_enabled: r.get(9)?,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some(r) = row else {
            return Err(CredentialError::InvalidToken);
        };
        if r.revoked_at_ms.is_some()
            || r.agent_status != "active"
            || r.needs_owner_reconfirmation != 0
        {
            return Err(CredentialError::TokenRevoked);
        }
        if r.expires_at_ms <= now_ms {
            return Err(CredentialError::TokenExpired);
        }
        if r.channel != required_channel.as_str() {
            return Err(CredentialError::ChannelMismatch {
                expected: required_channel.as_str().to_owned(),
                actual: r.channel,
            });
        }
        let channel_enabled = match required_channel {
            TokenChannel::Rest => r.rest_enabled != 0,
            TokenChannel::Mcp => r.mcp_enabled != 0,
        };
        if !channel_enabled {
            return Err(CredentialError::TokenRevoked);
        }
        Ok(VerifiedAgentToken {
            token_uid: r.token_uid,
            agent_id: r.agent_id,
            channel: required_channel,
            project_uid: r.project_uid,
        })
    }

    /// Emergency revoke ALL tokens, web sessions, channel switches, and queued jobs for an Agent immediately.
    pub async fn emergency_revoke_agent(
        &self,
        agent_id: i64,
        actor_uid: &str,
        now_ms: i64,
    ) -> Result<usize, CredentialError> {
        let actor = actor_uid.to_owned();
        let revoked = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let agent_meta: Option<(String, Option<i64>)> = tx
                    .query_row(
                        "SELECT agent_uid, web_user_id FROM agents WHERE id = ?1",
                        [agent_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let n = tx.execute(
                    "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE agent_id = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, agent_id],
                )?;
                tx.execute(
                    "UPDATE agents SET status = 'revoked', rest_enabled = 0, mcp_enabled = 0,
                            web_login_enabled = 0, updated_at_ms = ?1 WHERE id = ?2",
                    params![now_ms, agent_id],
                )?;
                if let Some((ref ag_uid, web_uid)) = agent_meta {
                    if let Some(u) = web_uid {
                        tx.execute(
                            "UPDATE sessions SET revoked_at_ms = ?1 WHERE user_id = ?2 AND revoked_at_ms IS NULL",
                            params![now_ms, u],
                        )?;
                        tx.execute(
                            "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
                            params![now_ms.to_string(), u],
                        )?;
                    }
                    // Cancel any pending/running/waiting jobs belonging to this Agent
                    let mut job_stmt = tx.prepare(
                        "SELECT job_id, payload_json FROM job_queue WHERE status IN ('pending', 'running', 'waiting')",
                    )?;
                    let jids: Vec<String> = job_stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                        .filter_map(Result::ok)
                        .filter(|(_, p)| {
                            serde_json::from_str::<serde_json::Value>(p)
                                .ok()
                                .and_then(|v| {
                                    v.get("agent_uid")
                                        .or_else(|| v.get("subject_uid"))
                                        .and_then(|s| s.as_str())
                                        .map(|s| s == ag_uid)
                                })
                                .unwrap_or(false)
                        })
                        .map(|(j, _)| j)
                        .collect();
                    drop(job_stmt);
                    for jid in jids {
                        tx.execute(
                            "UPDATE job_queue SET status = 'canceled', lease_owner = NULL, lease_token = NULL,
                                    lease_expires_at_ms = NULL, updated_at_ms = ?1 WHERE job_id = ?2",
                            params![now_ms, jid],
                        )?;
                    }
                }
                let gen_val: i64 = tx.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                     VALUES ('agent_tokens', ?1, 'emergency_revoke', ?2, ?3, ?4)",
                    params![format!("agent#{agent_id}"), gen_val, actor, now_ms],
                )?;
                tx.commit()?;
                Ok(n)
            })
            .await?;
        Ok(revoked)
    }

    /// Envelope-encrypt a provider secret using a fresh 256-bit DEK wrapped by the active external master key.
    pub async fn store_provider_secret(
        &self,
        keyring: &MasterKeyRing,
        provider_name: &str,
        plaintext_secret: &str,
        now_ms: i64,
    ) -> Result<ProviderSecretSummary, CredentialError> {
        let version = keyring.active_version();
        let master_key = keyring.get(version)?;
        let secret_uid = format!("psec-{}", encode_hex(&random_bytes(10)?));

        let dek_vec = random_bytes(32)?;
        let dek: [u8; 32] = dek_vec
            .try_into()
            .map_err(|_| CredentialError::Crypto("dek length".to_owned()))?;
        let wrapped_dek = aead_seal(master_key, &version.to_be_bytes(), &dek)?;
        let ciphertext = aead_seal(&dek, secret_uid.as_bytes(), plaintext_secret.as_bytes())?;
        let fp = fingerprint_of(plaintext_secret);

        let suid = secret_uid.clone();
        let pname = provider_name.to_owned();
        let fp_db = fp.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO provider_secrets (
                        secret_uid, provider_name, key_version, wrapped_dek_hex,
                        ciphertext_hex, fingerprint, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                    params![
                        suid,
                        pname,
                        i64::from(version),
                        wrapped_dek,
                        ciphertext,
                        fp_db,
                        now_ms
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(ProviderSecretSummary {
            secret_uid,
            provider_name: provider_name.to_owned(),
            key_version: version,
            fingerprint: fp,
        })
    }

    /// Decrypt a provider secret using the matching external master key version.
    /// Refuses with `MissingMasterKey` if the required key version is not loaded!
    pub async fn decrypt_provider_secret(
        &self,
        keyring: &MasterKeyRing,
        secret_uid: &str,
    ) -> Result<String, CredentialError> {
        let suid = secret_uid.to_owned();
        let row: Option<(i64, String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT key_version, wrapped_dek_hex, ciphertext_hex
                     FROM provider_secrets WHERE secret_uid = ?1",
                    [suid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        let Some((ver_i64, wrapped_dek, ciphertext)) = row else {
            return Err(CredentialError::SecretNotFound(secret_uid.to_owned()));
        };
        let version = u32::try_from(ver_i64)
            .map_err(|_| CredentialError::Crypto(format!("invalid key_version {ver_i64}")))?;
        let master_key = keyring.get(version)?;
        let dek_vec = aead_open(master_key, &version.to_be_bytes(), &wrapped_dek)?;
        let mut dek: [u8; 32] = dek_vec
            .try_into()
            .map_err(|_| CredentialError::Crypto("unwrapped dek length".to_owned()))?;
        let plain_bytes = aead_open(&dek, secret_uid.as_bytes(), &ciphertext)?;
        dek.fill(0);
        String::from_utf8(plain_bytes).map_err(|e| CredentialError::Crypto(e.to_string()))
    }

    /// Re-wrap all stored provider secrets' DEKs to the active master key version atomically.
    pub async fn rotate_provider_secrets(
        &self,
        keyring: &MasterKeyRing,
        now_ms: i64,
    ) -> Result<usize, CredentialError> {
        let target_ver = keyring.active_version();
        let keyring_clone = keyring.clone();

        let count_res: Result<usize, CredentialError> = self
            .pool
            .write(move |conn| {
                let target_key = match keyring_clone.get(target_ver) {
                    Ok(k) => *k,
                    Err(e) => return Ok(Err(e)),
                };
                let tx = conn.unchecked_transaction()?;
                let mut stmt = tx.prepare(
                    "SELECT secret_uid, key_version, wrapped_dek_hex FROM provider_secrets",
                )?;
                let all_rows: Vec<(String, i64, String)> = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                let mut count = 0usize;
                for (suid, old_ver_i64, old_wrapped) in all_rows {
                    let old_ver = match u32::try_from(old_ver_i64) {
                        Ok(v) => v,
                        Err(_) => {
                            return Ok(Err(CredentialError::Crypto(format!(
                                "invalid key_version {old_ver_i64}"
                            ))));
                        }
                    };
                    if old_ver == target_ver {
                        continue;
                    }
                    let old_key = match keyring_clone.get(old_ver) {
                        Ok(k) => k,
                        Err(e) => return Ok(Err(e)),
                    };
                    let dek_vec = match aead_open(old_key, &old_ver.to_be_bytes(), &old_wrapped) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    let mut dek: [u8; 32] = match dek_vec.try_into() {
                        Ok(d) => d,
                        Err(_) => return Ok(Err(CredentialError::Crypto("dek length".to_owned()))),
                    };
                    let new_wrapped = match aead_seal(&target_key, &target_ver.to_be_bytes(), &dek) {
                        Ok(w) => w,
                        Err(e) => {
                            dek.fill(0);
                            return Ok(Err(e));
                        }
                    };
                    dek.fill(0);
                    let updated = tx.execute(
                        "UPDATE provider_secrets
                         SET key_version = ?1, wrapped_dek_hex = ?2, updated_at_ms = ?3
                         WHERE secret_uid = ?4 AND key_version = ?5",
                        params![
                            i64::from(target_ver),
                            new_wrapped,
                            now_ms,
                            suid,
                            old_ver_i64
                        ],
                    )?;
                    count += updated;
                }
                if count > 0 {
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES ('secret-rotate', 'root_admin', 'provider_secrets.rotate', 'allowed', ?1, ?2)",
                        params![
                            format!("rotated {count} secrets to key_version={target_ver}"),
                            now_ms.to_string()
                        ],
                    )?;
                }
                tx.commit()?;
                Ok(Ok(count))
            })
            .await?;
        count_res
    }
}
