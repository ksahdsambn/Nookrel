//! Online Backup Chain, Zstd Compression, Separate-Key AES-256-GCM Envelope Encryption,
//! Independent Media Replication, Retention Pruning, and Encrypted Offline Export
//! (T148, PRD 12.2, 13.5, 14.2, 16#4a).

use crate::config::load_restricted_master_key;
use crate::credentials::MasterKeyRing;
use crate::db::{DbError, DbPool};
use crate::file_store::{FileStore, validate_safe_rel_path};
use crate::governance::GovernanceService;
use crate::limits::{LimitError, ResourceGovernor};
use crate::observability::record_denied_audit;
use crate::project_export::decode_base64;
use nookrel_contracts::backup::{
    BACKUP_FORMAT_VERSION, BackupAuthPreservationMeta, BackupBlobEntry, BackupBlockEntry,
    BackupChainStatusDto, BackupCompensationState, BackupConfigDto, BackupKind, BackupListResponse,
    BackupPointManifest, BackupRecoveryInstructions, BackupRecoveryPointDto,
    BackupSqliteRuntimeInfo, BackupTombstoneEntry, BackupVerifyReportDto,
    DEFAULT_BACKUP_BLOCK_SIZE_BYTES, OFFLINE_EXPORT_FORMAT_VERSION,
    OFFLINE_EXPORT_FORMAT_VERSION_V2, OfflineExportManifestDto, OfflineExportSummaryDto,
    OfflineImportReportDto, OfflineVerifyReportDto, PruneBackupsResponse,
    UpdateBackupConfigRequest,
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use thiserror::Error;

const MAX_OFFLINE_DECOMPRESSED_BYTES: usize = 128 * 1024 * 1024;
const MS_PER_DAY: i64 = 24 * 60 * 60 * 1_000;
/// Streaming chunked AES-256-GCM blob format magic (`NKSTRM01`, 8 bytes).
const STREAM_BLOB_MAGIC: &[u8; 8] = b"NKSTRM01";
/// Streaming v2 offline archive format magic (`NKOFFV02`, 8 bytes, O(1) memory).
const OFFLINE_STREAM_MAGIC: &[u8; 8] = b"NKOFFV02";
const OFFLINE_TAG_META: u8 = 0x01;
const OFFLINE_TAG_DB: u8 = 0x02;
const OFFLINE_TAG_BLOB: u8 = 0x03;
const OFFLINE_TAG_END: u8 = 0xFF;
const MAX_OFFLINE_HEADER_BYTES: usize = 256 * 1024;
const MAX_OFFLINE_META_BYTES: usize = 4 * 1024 * 1024;
/// Compressed frame size per streaming AEAD record (256 KiB, O(1) RAM regardless of blob size).
const STREAM_BLOB_CHUNK_BYTES: usize = 256 * 1024;
/// Streaming file read/copy/hash buffer size (64 KiB).
const STREAM_IO_BUF_BYTES: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("heavy job concurrency limit reached: {0}")]
    Busy(String),
    #[error("backup paused under resource protection ({code}): {message}")]
    Paused { code: &'static str, message: String },
    #[error("backup key error: {0}")]
    KeyError(String),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("verification failed: {0}")]
    VerificationFailed(String),
    #[error("replication failed: {0}")]
    ReplicationFailed(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for BackupError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for BackupError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for BackupError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Optional deterministic fault-injection hook for T148 reliability tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupFaultInjection {
    None,
    DropFirstBlob,
    CorruptFirstBlock,
    FailReplication,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfflineBundleBlob {
    blake3_hex: String,
    sha256_hex: String,
    size_bytes: i64,
    rel_path: String,
    content_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfflineBundlePayload {
    export_id: String,
    backup_id: String,
    baseline_id: String,
    chain_ids: Vec<String>,
    format_version: String,
    db_replica_sha256: String,
    db_replica_b64: String,
    blobs: Vec<OfflineBundleBlob>,
    auth_preservation: BackupAuthPreservationMeta,
    sqlite_runtime: BackupSqliteRuntimeInfo,
    compensation_state: BackupCompensationState,
    created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfflineArchiveEnvelope {
    format_version: String,
    export_id: String,
    backup_id: String,
    key_version: u32,
    cipher: String,
    compression: String,
    encrypted_dek_hex: String,
    ciphertext_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfflineStreamEnvelopeHeader {
    format_version: String,
    export_id: String,
    backup_id: String,
    key_version: u32,
    cipher: String,
    compression: String,
    encrypted_dek_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfflineStreamMetadata {
    export_id: String,
    backup_id: String,
    baseline_id: String,
    chain_ids: Vec<String>,
    format_version: String,
    db_total_bytes: u64,
    db_replica_sha256: String,
    blob_count: usize,
    object_count: usize,
    auth_preservation: BackupAuthPreservationMeta,
    sqlite_runtime: BackupSqliteRuntimeInfo,
    compensation_state: BackupCompensationState,
    created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfflineStreamBlobMeta {
    blake3_hex: String,
    sha256_hex: String,
    size_bytes: i64,
    rel_path: String,
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn decode_hex(s: &str) -> Result<Vec<u8>, BackupError> {
    let clean = s.trim();
    if !clean.len().is_multiple_of(2) {
        return Err(BackupError::Crypto("odd hex string length".to_owned()));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for i in (0..clean.len()).step_by(2) {
        let b = u8::from_str_radix(&clean[i..i + 2], 16)
            .map_err(|e| BackupError::Crypto(format!("invalid hex: {e}")))?;
        out.push(b);
    }
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

fn rand_hex(len: usize) -> Result<String, BackupError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| BackupError::Crypto(format!("CSPRNG failed: {e}")))?;
    Ok(hex_lower(&buf))
}

fn aead_seal_bytes(
    key_bytes: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, BackupError> {
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| BackupError::Crypto("invalid AES-256-GCM key".to_owned()))?;
    let key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| BackupError::Crypto(format!("nonce CSPRNG failed: {e}")))?;
    let mut in_out = plaintext.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(aad),
        &mut in_out,
    )
    .map_err(|_| BackupError::Crypto("AES-256-GCM seal failed".to_owned()))?;
    let mut combined = Vec::with_capacity(12 + in_out.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&in_out);
    Ok(combined)
}

fn aead_open_bytes(
    key_bytes: &[u8; 32],
    aad: &[u8],
    combined: &[u8],
) -> Result<Vec<u8>, BackupError> {
    if combined.len() < 12 + 16 {
        return Err(BackupError::Crypto("ciphertext truncated".to_owned()));
    }
    let nonce_bytes: [u8; 12] = combined[..12]
        .try_into()
        .map_err(|_| BackupError::Crypto("bad nonce".to_owned()))?;
    let mut ct = combined[12..].to_vec();
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| BackupError::Crypto("invalid AES-256-GCM key".to_owned()))?;
    let key = LessSafeKey::new(unbound);
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(aad),
            &mut ct,
        )
        .map_err(|_| BackupError::Crypto("AES-256-GCM decrypt/authentication failed".to_owned()))?;
    Ok(plain.to_vec())
}

fn zstd_compress(plain: &[u8]) -> Result<Vec<u8>, BackupError> {
    zstd::encode_all(Cursor::new(plain), 3)
        .map_err(|e| BackupError::Io(format!("zstd compress failed: {e}")))
}

fn zstd_decompress_bounded(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, BackupError> {
    let decoder = zstd::stream::read::Decoder::new(Cursor::new(compressed))
        .map_err(|e| BackupError::Crypto(format!("zstd decode header failed: {e}")))?;
    let mut limited = decoder.take((max_bytes + 1) as u64);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|e| BackupError::Crypto(format!("zstd decode failed: {e}")))?;
    if out.len() > max_bytes {
        return Err(BackupError::VerificationFailed(
            "decompressed backup payload exceeds safety limit".to_owned(),
        ));
    }
    Ok(out)
}

fn map_limit_err(err: LimitError) -> BackupError {
    match err {
        LimitError::BackpressureConcurrency { .. } | LimitError::BackpressureQueueFull { .. } => {
            BackupError::Busy(err.to_string())
        }
        other => BackupError::Paused {
            code: other.error_code(),
            message: other.to_string(),
        },
    }
}

fn sha256_file_streaming(path: &Path) -> Result<(String, u64), BackupError> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; STREAM_IO_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((hex_lower(&hasher.finalize()), total))
}

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
    written: u64,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            written: 0,
        }
    }

    fn finish(mut self) -> Result<(W, String, u64), std::io::Error> {
        self.inner.flush()?;
        Ok((self.inner, hex_lower(&self.hasher.finalize()), self.written))
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written = self.written.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
    read_bytes: u64,
}

impl<R: Read> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            read_bytes: 0,
        }
    }

    fn finalize_sha256(self) -> (String, u64) {
        (hex_lower(&self.hasher.finalize()), self.read_bytes)
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
            self.read_bytes = self.read_bytes.saturating_add(n as u64);
        }
        Ok(n)
    }
}

fn make_chunk_nonce(prefix: &[u8; 8], chunk_index: u32) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..8].copy_from_slice(prefix);
    nonce[8..12].copy_from_slice(&chunk_index.to_le_bytes());
    nonce
}

fn make_chunk_aad(base_aad: &[u8], chunk_index: u64, flags: u8) -> Vec<u8> {
    let mut aad = Vec::with_capacity(base_aad.len() + 16);
    aad.extend_from_slice(base_aad);
    aad.extend_from_slice(b":chunk:");
    aad.extend_from_slice(&chunk_index.to_le_bytes());
    aad.push(flags);
    aad
}

/// Framed streaming AES-256-GCM writer (`NKSTRM01`) with O(1) memory (`STREAM_BLOB_CHUNK_BYTES`).
struct ChunkedAeadWriter<W: Write> {
    inner: W,
    key: LessSafeKey,
    base_aad: Vec<u8>,
    nonce_prefix: [u8; 8],
    chunk_index: u32,
    buf: Vec<u8>,
}

impl<W: Write> ChunkedAeadWriter<W> {
    fn new(mut inner: W, key_bytes: &[u8; 32], base_aad: &[u8]) -> Result<Self, BackupError> {
        let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
            .map_err(|_| BackupError::Crypto("invalid AES-256-GCM key".to_owned()))?;
        let key = LessSafeKey::new(unbound);
        let mut nonce_prefix = [0u8; 8];
        getrandom::fill(&mut nonce_prefix)
            .map_err(|e| BackupError::Crypto(format!("stream nonce CSPRNG failed: {e}")))?;

        inner.write_all(STREAM_BLOB_MAGIC)?;
        inner.write_all(&(STREAM_BLOB_CHUNK_BYTES as u32).to_le_bytes())?;
        inner.write_all(&nonce_prefix)?;

        Ok(Self {
            inner,
            key,
            base_aad: base_aad.to_vec(),
            nonce_prefix,
            chunk_index: 0,
            buf: Vec::with_capacity(STREAM_BLOB_CHUNK_BYTES + 16),
        })
    }

    fn flush_frame(&mut self, is_final: bool) -> std::io::Result<()> {
        let flags: u8 = if is_final { 0x01 } else { 0x00 };
        let nonce = make_chunk_nonce(&self.nonce_prefix, self.chunk_index);
        let aad = make_chunk_aad(&self.base_aad, u64::from(self.chunk_index), flags);

        let mut frame_buf = Vec::with_capacity(self.buf.len() + 16);
        frame_buf.extend_from_slice(&self.buf);
        self.buf.clear();

        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad.as_slice()),
                &mut frame_buf,
            )
            .map_err(|_| std::io::Error::other("streaming AES-256-GCM seal failed"))?;

        let ct_len = u32::try_from(frame_buf.len())
            .map_err(|_| std::io::Error::other("encrypted frame exceeds u32"))?;
        self.inner.write_all(&[flags])?;
        self.inner.write_all(&ct_len.to_le_bytes())?;
        self.inner.write_all(&frame_buf)?;

        self.chunk_index = self
            .chunk_index
            .checked_add(1)
            .ok_or_else(|| std::io::Error::other("streaming chunk counter overflow"))?;
        Ok(())
    }

    fn finish(mut self) -> Result<W, BackupError> {
        self.flush_frame(true)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for ChunkedAeadWriter<W> {
    fn write(&mut self, mut src: &[u8]) -> std::io::Result<usize> {
        let total = src.len();
        while !src.is_empty() {
            let space = STREAM_BLOB_CHUNK_BYTES.saturating_sub(self.buf.len());
            let take = space.min(src.len());
            self.buf.extend_from_slice(&src[..take]);
            src = &src[take..];
            if self.buf.len() >= STREAM_BLOB_CHUNK_BYTES {
                self.flush_frame(false)?;
            }
        }
        Ok(total)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Framed streaming AES-256-GCM reader (`NKSTRM01`) authenticating chunk order,
/// object AAD, final-frame flag, and exact EOF with O(1) memory.
struct ChunkedAeadReader<R: Read> {
    inner: R,
    key: LessSafeKey,
    base_aad: Vec<u8>,
    nonce_prefix: [u8; 8],
    max_chunk_bytes: usize,
    chunk_index: u32,
    cur_plain: Vec<u8>,
    cur_pos: usize,
    eof: bool,
}

impl<R: Read> ChunkedAeadReader<R> {
    fn new_after_magic(
        mut inner: R,
        key_bytes: &[u8; 32],
        base_aad: &[u8],
    ) -> Result<Self, BackupError> {
        let mut hdr = [0u8; 12];
        inner
            .read_exact(&mut hdr)
            .map_err(|_| BackupError::Crypto("truncated streaming blob header".to_owned()))?;
        let chunk_size = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        if chunk_size == 0 || chunk_size > 4 * 1024 * 1024 {
            return Err(BackupError::Crypto(format!(
                "invalid streaming chunk size: {chunk_size}"
            )));
        }
        let mut nonce_prefix = [0u8; 8];
        nonce_prefix.copy_from_slice(&hdr[4..12]);
        let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
            .map_err(|_| BackupError::Crypto("invalid AES-256-GCM key".to_owned()))?;
        Ok(Self {
            inner,
            key: LessSafeKey::new(unbound),
            base_aad: base_aad.to_vec(),
            nonce_prefix,
            max_chunk_bytes: chunk_size,
            chunk_index: 0,
            cur_plain: Vec::new(),
            cur_pos: 0,
            eof: false,
        })
    }

    fn read_next_frame(&mut self) -> std::io::Result<()> {
        let mut hdr = [0u8; 5];
        self.inner.read_exact(&mut hdr).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("truncated streaming AEAD frame header: {e}"),
            )
        })?;
        let flags = hdr[0];
        if flags != 0x00 && flags != 0x01 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid streaming AEAD frame flags: {flags:#x}"),
            ));
        }
        let ct_len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
        if ct_len < 16 || ct_len > self.max_chunk_bytes + 16 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid streaming AEAD frame length: {ct_len}"),
            ));
        }
        let mut ct = vec![0u8; ct_len];
        self.inner.read_exact(&mut ct).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("truncated streaming AEAD ciphertext: {e}"),
            )
        })?;

        let nonce = make_chunk_nonce(&self.nonce_prefix, self.chunk_index);
        let aad = make_chunk_aad(&self.base_aad, u64::from(self.chunk_index), flags);
        let plain = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad.as_slice()),
                &mut ct,
            )
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "streaming AES-256-GCM decrypt/authentication failed",
                )
            })?;
        let plain_len = plain.len();
        ct.truncate(plain_len);
        self.cur_plain = ct;
        self.cur_pos = 0;

        self.chunk_index = self
            .chunk_index
            .checked_add(1)
            .ok_or_else(|| std::io::Error::other("streaming chunk counter overflow"))?;

        if flags == 0x01 {
            self.eof = true;
            let mut trailing = [0u8; 1];
            if self.inner.read(&mut trailing)? != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "trailing unauthenticated bytes after final streaming AEAD frame",
                ));
            }
        }
        Ok(())
    }

    /// Ensure the final `flags=0x01` frame and exact EOF were authenticated (even when the
    /// zstd decoder finished on an exact frame boundary before an empty final frame).
    fn finish_verify_eof(&mut self) -> Result<(), BackupError> {
        while !self.eof {
            self.read_next_frame()
                .map_err(|e| BackupError::Crypto(e.to_string()))?;
            if !self.cur_plain.is_empty() {
                return Err(BackupError::Crypto(
                    "unexpected trailing plaintext after zstd stream end".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for ChunkedAeadReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.cur_pos < self.cur_plain.len() {
                let avail = self.cur_plain.len() - self.cur_pos;
                let n = avail.min(out.len());
                out[..n].copy_from_slice(&self.cur_plain[self.cur_pos..self.cur_pos + n]);
                self.cur_pos += n;
                return Ok(n);
            }
            if self.eof {
                return Ok(0);
            }
            self.read_next_frame()?;
        }
    }
}

/// Stream a source file directly through Zstd + framed AES-256-GCM (`NKSTRM01`) into an
/// atomically renamed destination file with O(1) RAM. Verifies `expected_plain_sha256` on the fly
/// and returns `(enc_sha256, enc_size_bytes)`.
fn encrypt_blob_file_streaming(
    src_path: &Path,
    dst_path: &Path,
    expected_plain_sha256: &str,
    dek: &[u8; 32],
    aad: &[u8],
) -> Result<(String, usize), BackupError> {
    if let Some(parent) = dst_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        dst_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("blob"),
        rand_hex(6)?
    );
    let tmp_path = dst_path.with_file_name(tmp_name);

    let res = (|| -> Result<(String, usize), BackupError> {
        let mut src_file = File::open(src_path)?;
        let out_file = File::create(&tmp_path)?;
        let buf_writer = BufWriter::with_capacity(STREAM_IO_BUF_BYTES, out_file);
        let hash_writer = HashingWriter::new(buf_writer);
        let aead_writer = ChunkedAeadWriter::new(hash_writer, dek, aad)?;
        let mut zstd_enc = zstd::stream::write::Encoder::new(aead_writer, 3)
            .map_err(|e| BackupError::Io(format!("zstd streaming encoder init failed: {e}")))?;

        let mut plain_hasher = Sha256::new();
        let mut io_buf = [0u8; STREAM_IO_BUF_BYTES];
        loop {
            let n = src_file.read(&mut io_buf)?;
            if n == 0 {
                break;
            }
            plain_hasher.update(&io_buf[..n]);
            zstd_enc.write_all(&io_buf[..n])?;
        }
        let actual_plain_sha = hex_lower(&plain_hasher.finalize());
        if actual_plain_sha != expected_plain_sha256 {
            return Err(BackupError::VerificationFailed(format!(
                "source blob checksum mismatch during streaming backup (expected {expected_plain_sha256}, got {actual_plain_sha})"
            )));
        }

        let aead_writer = zstd_enc
            .finish()
            .map_err(|e| BackupError::Io(format!("zstd streaming finish failed: {e}")))?;
        let hash_writer = aead_writer.finish()?;
        let (buf_writer, enc_sha, enc_len) = hash_writer.finish()?;
        let out_file = buf_writer
            .into_inner()
            .map_err(|e| BackupError::Io(format!("flush encrypted blob failed: {}", e.error())))?;
        out_file.sync_all()?;
        drop(out_file);
        fs::rename(&tmp_path, dst_path)?;
        Ok((enc_sha, enc_len as usize))
    })();

    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

/// Stream-decrypt and verify an encrypted backup blob (supporting BOTH `NKSTRM01` streaming
/// format with O(1) RAM for >128 MiB / 1 GiB blobs AND legacy v1 single-shot format!).
/// Optionally writes decrypted plaintext to `sink` (when reconstructing for restore/export).
fn verify_or_decrypt_blob_file(
    enc_path: &Path,
    expected_enc_sha: Option<&str>,
    expected_plain_sha: &str,
    declared_plain_size: u64,
    dek: &[u8; 32],
    aad: &[u8],
    mut sink: Option<&mut dyn Write>,
) -> Result<u64, BackupError> {
    let file = File::open(enc_path)?;
    let mut hash_reader = HashingReader::new(BufReader::with_capacity(STREAM_IO_BUF_BYTES, file));

    let mut head = [0u8; 8];
    let mut head_len = 0usize;
    while head_len < head.len() {
        let n = hash_reader.read(&mut head[head_len..])?;
        if n == 0 {
            break;
        }
        head_len += n;
    }

    if head_len == STREAM_BLOB_MAGIC.len() && &head == STREAM_BLOB_MAGIC {
        let aead_reader = ChunkedAeadReader::new_after_magic(hash_reader, dek, aad)?;
        let mut decoder = zstd::stream::read::Decoder::new(aead_reader)
            .map_err(|e| BackupError::Crypto(format!("zstd stream decode init failed: {e}")))?;
        let mut plain_hasher = Sha256::new();
        let mut buf = [0u8; STREAM_IO_BUF_BYTES];
        let mut total_plain = 0u64;
        // Guard against zstd bombs while supporting arbitrarily large legitimate blobs (e.g. 1 GiB+).
        let max_allowed = declared_plain_size.saturating_add(4096);
        loop {
            let n = decoder
                .read(&mut buf)
                .map_err(|e| BackupError::Crypto(format!("zstd/aead stream read failed: {e}")))?;
            if n == 0 {
                break;
            }
            total_plain = total_plain.saturating_add(n as u64);
            if total_plain > max_allowed {
                return Err(BackupError::VerificationFailed(
                    "decompressed blob exceeds declared size safety bound".to_owned(),
                ));
            }
            plain_hasher.update(&buf[..n]);
            if let Some(ref mut w) = sink {
                w.write_all(&buf[..n])?;
            }
        }
        let buf_reader = decoder.finish();
        if !buf_reader.buffer().is_empty() {
            return Err(BackupError::Crypto(
                "unexpected trailing bytes after zstd stream end".to_owned(),
            ));
        }
        let mut aead_reader = buf_reader.into_inner();
        aead_reader.finish_verify_eof()?;
        let (actual_enc_sha, _) = aead_reader.into_inner().finalize_sha256();
        if let Some(exp_enc) = expected_enc_sha
            && actual_enc_sha != exp_enc
        {
            return Err(BackupError::VerificationFailed(format!(
                "blob ciphertext sha256 mismatch (expected {exp_enc}, got {actual_enc_sha})"
            )));
        }
        let actual_plain_sha = hex_lower(&plain_hasher.finalize());
        if actual_plain_sha != expected_plain_sha {
            return Err(BackupError::VerificationFailed(
                "blob plaintext sha256 mismatch".to_owned(),
            ));
        }
        Ok(total_plain)
    } else {
        // Legacy v1 single-shot AES-256-GCM + Zstd format (backward compatibility).
        let mut ct = Vec::with_capacity(head_len + 1024);
        ct.extend_from_slice(&head[..head_len]);
        let max_v1_ct = (MAX_OFFLINE_DECOMPRESSED_BYTES + 4 * 1024 * 1024) as u64;
        let mut limited = hash_reader.take(max_v1_ct + 1);
        limited.read_to_end(&mut ct)?;
        if ct.len() as u64 > max_v1_ct {
            return Err(BackupError::VerificationFailed(
                "legacy v1 blob ciphertext exceeds safety bound".to_owned(),
            ));
        }
        let (actual_enc_sha, _) = limited.into_inner().finalize_sha256();
        if let Some(exp_enc) = expected_enc_sha
            && actual_enc_sha != exp_enc
        {
            return Err(BackupError::VerificationFailed(format!(
                "blob ciphertext sha256 mismatch (expected {exp_enc}, got {actual_enc_sha})"
            )));
        }
        let z = aead_open_bytes(dek, aad, &ct)?;
        let cap = (declared_plain_size as usize)
            .saturating_add(4096)
            .max(MAX_OFFLINE_DECOMPRESSED_BYTES);
        let plain = zstd_decompress_bounded(&z, cap)?;
        if sha256_hex(&plain) != expected_plain_sha {
            return Err(BackupError::VerificationFailed(
                "blob plaintext sha256 mismatch".to_owned(),
            ));
        }
        if let Some(ref mut w) = sink {
            w.write_all(&plain)?;
        }
        Ok(plain.len() as u64)
    }
}

fn copy_file_atomic_verified_streaming(
    src_path: &Path,
    dst_path: &Path,
) -> Result<(), BackupError> {
    let (src_sha, _) = sha256_file_streaming(src_path)
        .map_err(|e| BackupError::ReplicationFailed(format!("hash source failed: {e}")))?;
    if dst_path.is_file()
        && let Ok((existing_sha, _)) = sha256_file_streaming(dst_path)
        && existing_sha == src_sha
    {
        return Ok(());
    }
    if let Some(parent) = dst_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            BackupError::ReplicationFailed(format!("replication mkdir failed: {e}"))
        })?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        dst_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("rep"),
        rand_hex(6)?
    );
    let tmp_path = dst_path.with_file_name(tmp_name);
    let copy_res = (|| -> Result<(), BackupError> {
        let mut src = File::open(src_path)
            .map_err(|e| BackupError::ReplicationFailed(format!("open source failed: {e}")))?;
        let mut dst = File::create(&tmp_path)
            .map_err(|e| BackupError::ReplicationFailed(format!("create target failed: {e}")))?;
        let mut buf = [0u8; STREAM_IO_BUF_BYTES];
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|e| BackupError::ReplicationFailed(format!("read source failed: {e}")))?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])
                .map_err(|e| BackupError::ReplicationFailed(format!("write target failed: {e}")))?;
        }
        dst.sync_all()
            .map_err(|e| BackupError::ReplicationFailed(format!("sync target failed: {e}")))?;
        drop(dst);
        fs::rename(&tmp_path, dst_path)
            .map_err(|e| BackupError::ReplicationFailed(format!("rename target failed: {e}")))?;
        Ok(())
    })();
    if let Err(e) = copy_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    let (verify_sha, _) = sha256_file_streaming(dst_path)
        .map_err(|e| BackupError::ReplicationFailed(format!("readback failed: {e}")))?;
    if verify_sha != src_sha {
        return Err(BackupError::ReplicationFailed(format!(
            "replicated file checksum mismatch at {}",
            dst_path.display()
        )));
    }
    Ok(())
}

fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), BackupError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        rand_hex(6)?
    );
    let tmp_path = path.with_file_name(tmp_name);
    let res = (|| -> Result<(), BackupError> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

fn default_recovery_instructions() -> BackupRecoveryInstructions {
    BackupRecoveryInstructions {
        zh_cn: "恢复步骤：1) 使用独立的备份主密钥（绝不存放在备份目录或数据库中）验证备份链与 SHA-256 校验和；2) 从基线全量备份起按 parent_id 顺序重放所有增量块与文件对象；3) 恢复业务表时保留独立的 auth_generation、吊销记录与审计日志不可回滚。".to_owned(),
        en: "Recovery steps: 1) Verify backup chain and SHA-256 checksums using the separate backup master key (never stored in backup dir or DB); 2) Replay full baseline followed by each incremental parent_id chain and immutable blobs; 3) Preserve independent auth_generation, revocation_log, and append-only audit_logs outside business rollback.".to_owned(),
    }
}

fn is_active_human_root_admin(conn: &Connection, actor_uid: &str) -> Result<bool, rusqlite::Error> {
    let ok: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
               AND u.status = 'active'
               AND u.account_kind = 'human'
               AND tm.role = 'root_admin'",
            params![actor_uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ok.is_some())
}

/// Load a separate backup master key ring from a host key file strictly outside
/// `data_dir` and `backup_dir` (enforcing Unix 0600/0400 permissions).
pub fn load_backup_keyring_from_file(
    key_path: &Path,
    data_dir: &Path,
    backup_dir: &Path,
) -> Result<MasterKeyRing, BackupError> {
    let material = load_restricted_master_key(key_path, data_dir, backup_dir)
        .map_err(|e| BackupError::KeyError(e.to_string()))?;
    let derived = blake3::derive_key("nookrel.backup.master.v1", material.as_bytes());
    Ok(MasterKeyRing::new(1, derived))
}

/// Construct an ephemeral in-memory separate backup master key ring (for dev/tests when
/// `NOOKREL_BACKUP_KEY_FILE` is not configured). NEVER writes key material to disk or DB.
pub fn ephemeral_backup_keyring() -> Result<MasterKeyRing, BackupError> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key)
        .map_err(|e| BackupError::KeyError(format!("backup key CSPRNG failed: {e}")))?;
    Ok(MasterKeyRing::new(1, key))
}

#[derive(Clone)]
pub struct BackupService {
    pool: Arc<DbPool>,
    file_store: FileStore,
    governance: GovernanceService,
    keyring: Arc<RwLock<MasterKeyRing>>,
    governor: Option<ResourceGovernor>,
    state_dir: PathBuf,
    default_backup_dir: PathBuf,
    default_replication_dir: Option<PathBuf>,
    default_offline_dir: PathBuf,
}

impl BackupService {
    pub fn new(
        pool: Arc<DbPool>,
        file_store: FileStore,
        governance: GovernanceService,
        backup_keyring: MasterKeyRing,
        state_dir: impl AsRef<Path>,
    ) -> Self {
        let base = state_dir.as_ref();
        let default_backup_dir = base.join("backups");
        let default_offline_dir = base.join("offline_exports");
        Self {
            pool,
            file_store,
            governance,
            keyring: Arc::new(RwLock::new(backup_keyring)),
            governor: None,
            state_dir: base.to_path_buf(),
            default_backup_dir,
            default_replication_dir: None,
            default_offline_dir,
        }
    }

    fn normalize_lexical_path(path: &Path) -> Result<PathBuf, BackupError> {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self_cwd()?.join(path)
        };
        let mut out = PathBuf::new();
        for comp in abs.components() {
            match comp {
                std::path::Component::ParentDir => {
                    return Err(BackupError::Forbidden(
                        "parent directory traversal ('..') is forbidden in backup paths".to_owned(),
                    ));
                }
                std::path::Component::CurDir => {}
                other => out.push(other.as_os_str()),
            }
        }
        // Canonicalize the deepest existing ancestor so symlinks cannot escape sandbox bounds!
        let mut probe = out.as_path();
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        while !probe.exists() {
            if let Some(name) = probe.file_name() {
                tail.push(name.to_os_string());
            }
            match probe.parent() {
                Some(parent) if parent != probe => probe = parent,
                _ => break,
            }
        }
        if probe.exists()
            && let Ok(mut canon) = fs::canonicalize(probe)
        {
            for seg in tail.into_iter().rev() {
                canon.push(seg);
            }
            return Ok(canon);
        }
        Ok(out)
    }

    fn allowed_sandbox_roots(&self) -> Vec<PathBuf> {
        if let Ok(env_root) = std::env::var("NOOKREL_BACKUP_SANDBOX_ROOT") {
            let trimmed = env_root.trim();
            if !trimmed.is_empty()
                && let Ok(norm) = Self::normalize_lexical_path(Path::new(trimmed))
            {
                return vec![norm];
            }
        }
        let mut roots = Vec::new();
        for candidate in [
            Some(self.default_backup_dir.as_path()),
            Some(self.default_offline_dir.as_path()),
            self.default_replication_dir.as_deref(),
            Some(self.state_dir.as_path()),
        ]
        .into_iter()
        .flatten()
        {
            if let Ok(norm) = Self::normalize_lexical_path(candidate) {
                roots.push(norm);
            }
        }
        // Also allow sibling backup/replication/offline directories inside the dedicated instance
        // parent folder (e.g. `<instance_root>/{data,backups,rep_media,offline_out}`), while strictly
        // excluding filesystem root, `/tmp`, `/var`, or `/home` itself!
        if let Ok(norm_state) = Self::normalize_lexical_path(&self.state_dir)
            && let Some(parent) = norm_state.parent()
        {
            let temp_norm = Self::normalize_lexical_path(&std::env::temp_dir()).ok();
            let depth = parent.components().count();
            let is_broad_system_parent = depth <= 2
                || temp_norm.as_deref() == Some(parent)
                || matches!(
                    parent.to_string_lossy().as_ref(),
                    "/" | "/tmp" | "/var" | "/var/lib" | "/home" | "/root" | "/etc" | "/usr"
                );
            if !is_broad_system_parent {
                roots.push(parent.to_path_buf());
            }
        }
        roots
    }

    /// Validate that a caller-supplied backup directory or archive path stays strictly inside
    /// allowed backup sandbox bounds and never targets live DB files, blob store, or system dirs.
    pub fn validate_sandboxed_backup_path(
        &self,
        raw_path: &str,
        field_name: &str,
    ) -> Result<PathBuf, BackupError> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return Err(BackupError::InvalidInput(format!(
                "{field_name} cannot be empty"
            )));
        }
        if trimmed.contains('\0') {
            return Err(BackupError::InvalidInput(format!(
                "{field_name} contains forbidden NUL byte"
            )));
        }
        let resolved = Self::normalize_lexical_path(Path::new(trimmed))?;
        let lossy = resolved.to_string_lossy();
        for forbidden_prefix in [
            "/etc",
            "/proc",
            "/sys",
            "/dev",
            "/boot",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/root/.ssh",
        ] {
            if lossy == forbidden_prefix || lossy.starts_with(&format!("{forbidden_prefix}/")) {
                return Err(BackupError::Forbidden(format!(
                    "{field_name} targets restricted system path"
                )));
            }
        }

        if let Ok(live_db) = Self::normalize_lexical_path(self.pool.path())
            && (resolved == live_db || resolved.starts_with(&live_db))
        {
            return Err(BackupError::Forbidden(format!(
                "{field_name} cannot overwrite live SQLite database"
            )));
        }
        if let Ok(live_blobs) = Self::normalize_lexical_path(&self.file_store.blobs_dir())
            && (resolved == live_blobs || resolved.starts_with(&live_blobs))
        {
            return Err(BackupError::Forbidden(format!(
                "{field_name} cannot target live immutable blob store"
            )));
        }

        let roots = self.allowed_sandbox_roots();
        if !roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(BackupError::Forbidden(format!(
                "{field_name} is outside the permitted backup sandbox directory"
            )));
        }
        Ok(resolved)
    }

    /// Attach a `ResourceGovernor` to enforce `OperationClass::HeavyJob` (`max=1`),
    /// live memory-pressure throttling/pausing, and live storage-quota protection.
    pub fn with_governor(mut self, governor: ResourceGovernor) -> Self {
        self.governor = Some(governor);
        self
    }

    pub fn with_default_dirs(
        mut self,
        backup_dir: Option<PathBuf>,
        replication_dir: Option<PathBuf>,
        offline_dir: Option<PathBuf>,
    ) -> Self {
        if let Some(d) = backup_dir {
            self.default_backup_dir = d;
        }
        if replication_dir.is_some() {
            self.default_replication_dir = replication_dir;
        }
        if let Some(d) = offline_dir {
            self.default_offline_dir = d;
        }
        self
    }

    /// Rotate the active separate backup master key version in memory (old versions kept for decrypting existing chain points).
    pub fn rotate_backup_key(
        &self,
        new_version: u32,
        key_bytes: [u8; 32],
    ) -> Result<(), BackupError> {
        let mut guard = self
            .keyring
            .write()
            .map_err(|_| BackupError::KeyError("backup keyring lock poisoned".to_owned()))?;
        guard.add_key(new_version, key_bytes, true);
        Ok(())
    }

    pub fn active_key_version(&self) -> Result<u32, BackupError> {
        let guard = self
            .keyring
            .read()
            .map_err(|_| BackupError::KeyError("backup keyring lock poisoned".to_owned()))?;
        Ok(guard.active_version())
    }

    fn keyring_snapshot(&self) -> Result<MasterKeyRing, BackupError> {
        let guard = self
            .keyring
            .read()
            .map_err(|_| BackupError::KeyError("backup keyring lock poisoned".to_owned()))?;
        Ok(guard.clone())
    }

    async fn ensure_root_admin(
        &self,
        actor_uid: &str,
        action: &str,
        rid: &str,
    ) -> Result<(), BackupError> {
        let actor = actor_uid.trim().to_owned();
        let act = action.to_owned();
        let req = rid.to_owned();
        self.pool
            .write(move |conn| {
                if is_active_human_root_admin(conn, &actor)? {
                    return Ok(Ok(()));
                }
                let _ = record_denied_audit(
                    conn,
                    &req,
                    &actor,
                    &act,
                    "root_admin privilege required for backup operations",
                );
                Ok(Err(BackupError::Forbidden(
                    "root_admin privilege required".to_owned(),
                )))
            })
            .await?
    }

    pub async fn get_config(
        &self,
        actor_uid: &str,
        rid: &str,
    ) -> Result<BackupConfigDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.config_read", rid)
            .await?;
        self.load_effective_config().await
    }

    async fn load_effective_config(&self) -> Result<BackupConfigDto, BackupError> {
        let def_bak = self.default_backup_dir.to_string_lossy().to_string();
        let def_rep = self
            .default_replication_dir
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let def_off = self.default_offline_dir.to_string_lossy().to_string();
        let active_key_version = self.active_key_version()?;

        self.pool
            .read(move |conn| {
                struct BackupConfigRow {
                    backup_dir: String,
                    replication_target_dir: String,
                    offline_export_dir: String,
                    retention_days: i64,
                    full_interval_hours: i64,
                    incremental_interval_mins: i64,
                    require_replication: i64,
                    updated_by_uid: String,
                    updated_at_ms: i64,
                }
                let row: Option<BackupConfigRow> = conn
                    .query_row(
                        "SELECT backup_dir, replication_target_dir, offline_export_dir,
                                retention_days, full_interval_hours, incremental_interval_mins,
                                require_replication, updated_by_uid, updated_at_ms
                         FROM backup_config WHERE id = 1",
                        [],
                        |r| {
                            Ok(BackupConfigRow {
                                backup_dir: r.get(0)?,
                                replication_target_dir: r.get(1)?,
                                offline_export_dir: r.get(2)?,
                                retention_days: r.get(3)?,
                                full_interval_hours: r.get(4)?,
                                incremental_interval_mins: r.get(5)?,
                                require_replication: r.get(6)?,
                                updated_by_uid: r.get(7)?,
                                updated_at_ms: r.get(8)?,
                            })
                        },
                    )
                    .optional()?;
                let r = row.unwrap_or(BackupConfigRow {
                    backup_dir: String::new(),
                    replication_target_dir: String::new(),
                    offline_export_dir: String::new(),
                    retention_days: 30,
                    full_interval_hours: 24,
                    incremental_interval_mins: 30,
                    require_replication: 0,
                    updated_by_uid: "system".to_owned(),
                    updated_at_ms: 0,
                });
                Ok(BackupConfigDto {
                    backup_dir: if r.backup_dir.trim().is_empty() {
                        def_bak
                    } else {
                        r.backup_dir
                    },
                    replication_target_dir: if r.replication_target_dir.trim().is_empty() {
                        def_rep
                    } else {
                        r.replication_target_dir
                    },
                    offline_export_dir: if r.offline_export_dir.trim().is_empty() {
                        def_off
                    } else {
                        r.offline_export_dir
                    },
                    retention_days: r.retention_days.max(1),
                    full_interval_hours: r.full_interval_hours.max(1),
                    incremental_interval_mins: r.incremental_interval_mins.max(5),
                    require_replication: r.require_replication != 0,
                    active_key_version,
                    updated_by_uid: r.updated_by_uid,
                    updated_at_ms: r.updated_at_ms,
                })
            })
            .await
            .map_err(BackupError::from)
    }

    pub async fn update_config(
        &self,
        actor_uid: &str,
        req: UpdateBackupConfigRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<BackupConfigDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.config_update", rid)
            .await?;
        let mut cur = self.load_effective_config().await?;
        if let Some(v) = req.backup_dir {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                return Err(BackupError::InvalidInput(
                    "backup_dir cannot be empty".to_owned(),
                ));
            }
            let validated = self.validate_sandboxed_backup_path(trimmed, "backup_dir")?;
            cur.backup_dir = validated.to_string_lossy().to_string();
        }
        if let Some(v) = req.replication_target_dir {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                cur.replication_target_dir = String::new();
            } else {
                let validated =
                    self.validate_sandboxed_backup_path(trimmed, "replication_target_dir")?;
                cur.replication_target_dir = validated.to_string_lossy().to_string();
            }
        }
        if let Some(v) = req.offline_export_dir {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                return Err(BackupError::InvalidInput(
                    "offline_export_dir cannot be empty".to_owned(),
                ));
            }
            let validated = self.validate_sandboxed_backup_path(trimmed, "offline_export_dir")?;
            cur.offline_export_dir = validated.to_string_lossy().to_string();
        }
        if let Some(days) = req.retention_days {
            if !(1..=3650).contains(&days) {
                return Err(BackupError::InvalidInput(
                    "retention_days must be between 1 and 3650".to_owned(),
                ));
            }
            cur.retention_days = days;
        }
        if let Some(fh) = req.full_interval_hours {
            if !(1..=720).contains(&fh) {
                return Err(BackupError::InvalidInput(
                    "full_interval_hours must be between 1 and 720".to_owned(),
                ));
            }
            cur.full_interval_hours = fh;
        }
        if let Some(im) = req.incremental_interval_mins {
            if !(5..=1440).contains(&im) {
                return Err(BackupError::InvalidInput(
                    "incremental_interval_mins must be between 5 and 1440".to_owned(),
                ));
            }
            cur.incremental_interval_mins = im;
        }
        if let Some(rr) = req.require_replication {
            cur.require_replication = rr;
        }
        cur.updated_by_uid = actor_uid.trim().to_owned();
        cur.updated_at_ms = now_ms;

        let to_save = cur.clone();
        let rid_s = rid.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO backup_config (
                        id, backup_dir, replication_target_dir, offline_export_dir,
                        retention_days, full_interval_hours, incremental_interval_mins,
                        require_replication, updated_by_uid, updated_at_ms
                     ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(id) DO UPDATE SET
                        backup_dir = excluded.backup_dir,
                        replication_target_dir = excluded.replication_target_dir,
                        offline_export_dir = excluded.offline_export_dir,
                        retention_days = excluded.retention_days,
                        full_interval_hours = excluded.full_interval_hours,
                        incremental_interval_mins = excluded.incremental_interval_mins,
                        require_replication = excluded.require_replication,
                        updated_by_uid = excluded.updated_by_uid,
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        to_save.backup_dir,
                        to_save.replication_target_dir,
                        to_save.offline_export_dir,
                        to_save.retention_days,
                        to_save.full_interval_hours,
                        to_save.incremental_interval_mins,
                        i64::from(to_save.require_replication),
                        to_save.updated_by_uid,
                        to_save.updated_at_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'backup.config_updated', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        to_save.updated_by_uid,
                        format!(
                            "retention_days={},require_replication={}",
                            to_save.retention_days, to_save.require_replication
                        ),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(cur)
    }

    pub async fn list_backups(
        &self,
        actor_uid: &str,
        rid: &str,
    ) -> Result<BackupListResponse, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.list", rid)
            .await?;
        let config = self.load_effective_config().await?;
        let points: Vec<BackupRecoveryPointDto> = self
            .pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT backup_id, kind, status, baseline_id, parent_id, format_version,
                            key_version, commit_seq, db_data_version, sqlite_version,
                            auth_generation, object_count, changed_block_count, tombstone_count,
                            compressed_bytes, manifest_sha256, replication_target,
                            replication_verified, missing_objects_json, error_message, local_path,
                            created_by_uid, started_at_ms, finished_at_ms, expires_at_ms
                     FROM backup_recovery_points
                     ORDER BY started_at_ms DESC, rowid DESC",
                )?;
                let rows = stmt
                    .query_map([], map_point_row)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await?;

        let published: Vec<&BackupRecoveryPointDto> =
            points.iter().filter(|p| p.status == "published").collect();
        let failed_count = points.iter().filter(|p| p.status == "failed").count();
        let latest_pub = published.first().copied();
        let latest_full = published.iter().find(|p| p.kind == "full").copied();
        let chain_status = BackupChainStatusDto {
            healthy: !published.is_empty(),
            published_count: published.len(),
            failed_count,
            latest_published_id: latest_pub.map(|p| p.backup_id.clone()),
            latest_full_id: latest_full.map(|p| p.backup_id.clone()),
            latest_published_at_ms: latest_pub.and_then(|p| p.finished_at_ms),
            active_key_version: config.active_key_version,
            retention_days: config.retention_days,
            replication_target_dir: config.replication_target_dir.clone(),
        };

        Ok(BackupListResponse {
            points,
            chain_status,
            config,
        })
    }

    /// Run a full or incremental online backup point with Zstd compression, separate-key
    /// AES-256-GCM envelope encryption, in-use object pinning, full-chain pre-publish verification,
    /// and independent media replication.
    pub async fn run_backup(
        &self,
        actor_uid: &str,
        kind_opt: Option<BackupKind>,
        replication_override: Option<&str>,
        require_replication_override: Option<bool>,
        rid: &str,
        now_ms: i64,
    ) -> Result<BackupRecoveryPointDto, BackupError> {
        self.run_backup_with_fault(
            actor_uid,
            kind_opt,
            replication_override,
            require_replication_override,
            rid,
            now_ms,
            BackupFaultInjection::None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_backup_with_fault(
        &self,
        actor_uid: &str,
        kind_opt: Option<BackupKind>,
        replication_override: Option<&str>,
        require_replication_override: Option<bool>,
        rid: &str,
        now_ms: i64,
        fault: BackupFaultInjection,
    ) -> Result<BackupRecoveryPointDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.run", rid).await?;
        let _heavy_permit = if let Some(ref gov) = self.governor {
            Some(gov.check_heavy_job_admission(0, 0).map_err(map_limit_err)?)
        } else {
            None
        };
        let wall_start = std::time::Instant::now();
        let config = self.load_effective_config().await?;
        let keyring = self.keyring_snapshot()?;
        let key_version = keyring.active_version();
        let master_key = *keyring
            .get(key_version)
            .map_err(|e| BackupError::KeyError(e.to_string()))?;

        // Determine parent/baseline for incremental vs full
        let latest_published: Option<(String, String)> = self
            .pool
            .read(|conn| {
                conn.query_row(
                    "SELECT backup_id, baseline_id FROM backup_recovery_points
                     WHERE status = 'published'
                     ORDER BY started_at_ms DESC, rowid DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let kind = match kind_opt {
            Some(k) => k,
            None => {
                if latest_published.is_some() {
                    BackupKind::Incremental
                } else {
                    BackupKind::Full
                }
            }
        };

        let (parent_id, baseline_id, parent_manifest) = match kind {
            BackupKind::Full => (None, String::new(), None),
            BackupKind::Incremental => {
                let Some((pid, bid)) = latest_published else {
                    return Err(BackupError::InvalidInput(
                        "incremental backup requires an existing published full baseline"
                            .to_owned(),
                    ));
                };
                let bdir = PathBuf::from(&config.backup_dir);
                let p_man = load_point_manifest(&bdir, &pid)?;
                (Some(pid), bid, Some(p_man))
            }
        };

        let backup_id = format!("bak_{}_{}", kind.as_str(), rand_hex(8)?);
        let effective_baseline_id = if kind == BackupKind::Full {
            backup_id.clone()
        } else {
            baseline_id
        };
        let backup_root = PathBuf::from(&config.backup_dir);
        let point_dir = backup_root.join("points").join(&backup_id);
        let stage_dir = backup_root.join("staging").join(&backup_id);
        fs::create_dir_all(&stage_dir)?;

        let replication_target = match replication_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ov) => self
                .validate_sandboxed_backup_path(ov, "replication_target_dir")?
                .to_string_lossy()
                .to_string(),
            None => config.replication_target_dir.clone(),
        };
        let require_replication =
            require_replication_override.unwrap_or(config.require_replication);
        let expires_at_ms = now_ms + config.retention_days * MS_PER_DAY;
        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();

        // Insert running record (NOT published!)
        self.pool
            .write({
                let bid = backup_id.clone();
                let b_base = effective_baseline_id.clone();
                let p_id = parent_id.clone();
                let rep_tgt = replication_target.clone();
                let lpath = point_dir.to_string_lossy().to_string();
                let actor = actor.clone();
                move |conn| {
                    conn.execute(
                        "INSERT INTO backup_recovery_points (
                            backup_id, kind, status, baseline_id, parent_id, format_version,
                            key_version, replication_target, local_path, created_by_uid,
                            started_at_ms, expires_at_ms
                         ) VALUES (?1, ?2, 'running', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                        params![
                            bid,
                            kind.as_str(),
                            b_base,
                            p_id,
                            BACKUP_FORMAT_VERSION,
                            key_version,
                            rep_tgt,
                            lpath,
                            actor,
                            now_ms,
                            expires_at_ms
                        ],
                    )?;
                    Ok(())
                }
            })
            .await?;

        // Execute backup pipeline; on ANY error, mark `failed`, release pins, clean staging, NEVER publish!
        let run_res = self
            .execute_backup_pipeline(
                &backup_id,
                kind,
                &effective_baseline_id,
                parent_id.as_deref(),
                parent_manifest.as_ref(),
                &backup_root,
                &point_dir,
                &stage_dir,
                &replication_target,
                require_replication,
                key_version,
                &master_key,
                &keyring,
                &actor,
                now_ms,
                fault,
            )
            .await;

        // Always release object pins and remove staging directory!
        let _ = self
            .pool
            .write({
                let bid = backup_id.clone();
                move |conn| {
                    conn.execute(
                        "DELETE FROM backup_object_pins WHERE backup_id = ?1",
                        params![bid],
                    )?;
                    Ok(())
                }
            })
            .await;
        let _ = fs::remove_dir_all(&stage_dir);

        let elapsed_ms = wall_start.elapsed().as_millis() as i64;
        let finish_ts = now_ms + elapsed_ms;

        match run_res {
            Ok(pub_info) => {
                let miss_json = serde_json::to_string(&pub_info.missing_objects)
                    .unwrap_or_else(|_| "[]".to_owned());
                self.pool
                    .write({
                        let bid = backup_id.clone();
                        let rid_c = rid_s.clone();
                        let actor_c = actor.clone();
                        let msha = pub_info.manifest_sha256.clone();
                        let sqlv = pub_info.sqlite_version.clone();
                        move |conn| {
                            let tx = conn.transaction()?;
                            tx.execute(
                                "UPDATE backup_recovery_points
                                 SET status = 'published',
                                     commit_seq = ?1,
                                     db_data_version = ?2,
                                     sqlite_version = ?3,
                                     auth_generation = ?4,
                                     object_count = ?5,
                                     changed_block_count = ?6,
                                     tombstone_count = ?7,
                                     compressed_bytes = ?8,
                                     manifest_sha256 = ?9,
                                     replication_verified = ?10,
                                     missing_objects_json = ?11,
                                     finished_at_ms = ?12
                                 WHERE backup_id = ?13",
                                params![
                                    pub_info.commit_seq,
                                    pub_info.db_data_version,
                                    sqlv,
                                    pub_info.auth_generation,
                                    pub_info.object_count as i64,
                                    pub_info.changed_block_count as i64,
                                    pub_info.tombstone_count as i64,
                                    pub_info.compressed_bytes,
                                    msha,
                                    i64::from(pub_info.replication_verified),
                                    miss_json,
                                    finish_ts,
                                    bid
                                ],
                            )?;
                            tx.execute(
                                "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                                 VALUES (?1, ?2, 'backup.published', 'allowed', ?3, ?4)",
                                params![
                                    rid_c,
                                    actor_c,
                                    format!(
                                        "backup={bid},kind={},key_v={key_version},objects={},replicated={}",
                                        kind.as_str(),
                                        pub_info.object_count,
                                        pub_info.replication_verified
                                    ),
                                    finish_ts.to_string(),
                                ],
                            )?;
                            tx.commit()?;
                            Ok(())
                        }
                    })
                    .await?;

                self.load_point_dto(&backup_id).await
            }
            Err((err, missing)) => {
                let err_msg = err.to_string();
                let miss_json = serde_json::to_string(&missing).unwrap_or_else(|_| "[]".to_owned());
                // Remove partial unpublished local point directory so backup chain stays spotless!
                let _ = fs::remove_dir_all(&point_dir);
                let _ = self
                    .pool
                    .write({
                        let bid = backup_id.clone();
                        let rid_c = rid_s.clone();
                        let actor_c = actor.clone();
                        let err_c = err_msg.clone();
                        move |conn| {
                            let tx = conn.transaction()?;
                            tx.execute(
                                "UPDATE backup_recovery_points
                                 SET status = 'failed',
                                     replication_verified = 0,
                                     missing_objects_json = ?1,
                                     error_message = ?2,
                                     finished_at_ms = ?3
                                 WHERE backup_id = ?4",
                                params![miss_json, err_c, finish_ts, bid],
                            )?;
                            tx.execute(
                                "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                                 VALUES (?1, ?2, 'backup.run_failed', 'denied', ?3, ?4)",
                                params![
                                    rid_c,
                                    actor_c,
                                    format!("backup={bid},error={err_c}"),
                                    finish_ts.to_string(),
                                ],
                            )?;
                            tx.commit()?;
                            Ok(())
                        }
                    })
                    .await;
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_backup_pipeline(
        &self,
        backup_id: &str,
        kind: BackupKind,
        baseline_id: &str,
        parent_id: Option<&str>,
        parent_manifest: Option<&BackupPointManifest>,
        backup_root: &Path,
        point_dir: &Path,
        stage_dir: &Path,
        replication_target: &str,
        require_replication: bool,
        key_version: u32,
        master_key: &[u8; 32],
        keyring: &MasterKeyRing,
        actor_uid: &str,
        now_ms: i64,
        fault: BackupFaultInjection,
    ) -> Result<PublishedPointInfo, (BackupError, Vec<String>)> {
        // 1. Online step-by-step SQLite backup into staging replica (NEVER copy live main DB file!)
        let replica_path = stage_dir.join("replica.sqlite");
        let rep_clone = replica_path.clone();
        self.pool
            .read(move |src| {
                let mut dst = Connection::open(&rep_clone)?;
                let bk = Backup::new(src, &mut dst)?;
                bk.run_to_completion(128, Duration::from_millis(2), None)?;
                Ok(())
            })
            .await
            .map_err(|e| (BackupError::from(e), Vec::new()))?;

        // 2. Inspect logical commit boundary & referenced blobs EXCLUSIVELY from consistent replica DB
        //    inside `spawn_blocking` so the 1 Tokio worker thread is never stalled.
        let sidecar_auth_gen = self.governance.current_auth_generation().await.unwrap_or(1);
        let replica_path_inspect = replica_path.clone();
        let replica_meta = tokio::task::spawn_blocking(move || {
            inspect_consistent_replica(&replica_path_inspect, sidecar_auth_gen)
        })
        .await
        .map_err(|e| {
            (
                BackupError::Io(format!("backup inspect join failed: {e}")),
                Vec::new(),
            )
        })?
        .map_err(|e| (e, Vec::new()))?;

        // 3. Register active object pins in SQLite so concurrent GC cannot remove in-use blobs!
        let blobs_base = self.file_store.blobs_dir();
        let pin_rows: Vec<(String, String, String, String)> = replica_meta
            .referenced_blobs
            .iter()
            .enumerate()
            .map(|(i, b)| {
                (
                    format!("pin_{backup_id}_{i}"),
                    "file_blob".to_owned(),
                    b.blake3_hex.clone(),
                    b.rel_path.clone(),
                )
            })
            .collect();
        self.pool
            .write({
                let bid = backup_id.to_owned();
                move |conn| {
                    let tx = conn.transaction()?;
                    for (puid, okind, okey, rpath) in pin_rows {
                        tx.execute(
                            "INSERT OR REPLACE INTO backup_object_pins
                             (pin_uid, backup_id, object_kind, object_key, rel_path, created_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![puid, bid, okind, okey, rpath, now_ms],
                        )?;
                    }
                    tx.commit()?;
                    Ok(())
                }
            })
            .await
            .map_err(|e| (BackupError::from(e), Vec::new()))?;

        // 4–8. Run ALL heavy streaming disk I/O, Zstd, AES-256-GCM, verification, and replication
        //      inside `spawn_blocking` with O(1) bounded buffers (ZERO full-blob or full-DB Vec reads!).
        let bid_owned = backup_id.to_owned();
        let base_owned = baseline_id.to_owned();
        let parent_id_owned = parent_id.map(str::to_owned);
        let parent_manifest_owned = parent_manifest.cloned();
        let backup_root_owned = backup_root.to_path_buf();
        let point_dir_owned = point_dir.to_path_buf();
        let rep_target_owned = replication_target.to_owned();
        let master_key_copy = *master_key;
        let keyring_owned = keyring.clone();
        let actor_owned = actor_uid.to_owned();

        tokio::task::spawn_blocking(move || {
            execute_streaming_backup_blocking(
                &bid_owned,
                kind,
                &base_owned,
                parent_id_owned.as_deref(),
                parent_manifest_owned.as_ref(),
                &backup_root_owned,
                &point_dir_owned,
                &replica_path,
                &blobs_base,
                replica_meta,
                &rep_target_owned,
                require_replication,
                key_version,
                &master_key_copy,
                &keyring_owned,
                &actor_owned,
                now_ms,
                fault,
            )
        })
        .await
        .map_err(|e| {
            (
                BackupError::Io(format!("backup blocking task join failed: {e}")),
                Vec::new(),
            )
        })?
    }

    /// Verify a recovery point and its ENTIRE ancestry chain back to baseline_id.
    pub async fn verify_backup(
        &self,
        actor_uid: &str,
        backup_id: &str,
        rid: &str,
    ) -> Result<BackupVerifyReportDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.verify", rid)
            .await?;
        let point = self.load_point_dto(backup_id).await?;
        let config = self.load_effective_config().await?;
        let keyring = self.keyring_snapshot()?;
        let backup_root = PathBuf::from(&config.backup_dir);
        let rep_root = if !point.replication_target.trim().is_empty() {
            Some(PathBuf::from(&point.replication_target))
        } else {
            None
        };
        let bid = backup_id.to_owned();
        tokio::task::spawn_blocking(move || {
            verify_backup_chain_on_disk(&backup_root, &bid, &keyring, rep_root.as_deref())
        })
        .await
        .map_err(|e| BackupError::Io(format!("backup verify join failed: {e}")))?
    }

    /// Prune expired recovery points while strictly refusing to delete any baseline or parent
    /// still depended upon by an unexpired published recovery point!
    pub async fn prune_expired_backups(
        &self,
        actor_uid: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<PruneBackupsResponse, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.prune", rid)
            .await?;
        let config = self.load_effective_config().await?;
        let backup_root = PathBuf::from(&config.backup_dir);
        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();

        let (pruned_ids, protected_baseline_ids, remaining_published) = self
            .pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                type PtRow = (String, String, Option<String>, i64);
                let published: Vec<PtRow> = {
                    let mut stmt = tx.prepare(
                        "SELECT backup_id, baseline_id, parent_id, expires_at_ms
                         FROM backup_recovery_points
                         WHERE status = 'published'",
                    )?;
                    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                        .collect::<Result<Vec<_>, _>>()?
                };

                let parent_map: HashMap<String, Option<String>> = published
                    .iter()
                    .map(|(id, _, parent, _)| (id.clone(), parent.clone()))
                    .collect();
                let baseline_map: HashMap<String, String> = published
                    .iter()
                    .map(|(id, base, _, _)| (id.clone(), base.clone()))
                    .collect();

                // Collect EVERY ancestor & baseline depended on by ANY unexpired published point!
                let mut protected: BTreeSet<String> = BTreeSet::new();
                for (id, base, _, exp) in &published {
                    if *exp > now_ms {
                        protected.insert(id.clone());
                        protected.insert(base.clone());
                        let mut cursor = parent_map.get(id).cloned().flatten();
                        let mut hops = 0usize;
                        while let Some(pid) = cursor {
                            protected.insert(pid.clone());
                            if let Some(b) = baseline_map.get(&pid) {
                                protected.insert(b.clone());
                            }
                            cursor = parent_map.get(&pid).cloned().flatten();
                            hops += 1;
                            if hops > 1024 {
                                break;
                            }
                        }
                    }
                }

                let mut pruned_ids = Vec::new();
                let mut protected_expired = Vec::new();
                for (id, _, _, exp) in &published {
                    if *exp <= now_ms {
                        if protected.contains(id) {
                            protected_expired.push(id.clone());
                        } else {
                            tx.execute(
                                "UPDATE backup_recovery_points SET status = 'pruned' WHERE backup_id = ?1",
                                params![id],
                            )?;
                            pruned_ids.push(id.clone());
                        }
                    }
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'backup.pruned', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor,
                        format!(
                            "pruned={},protected={}",
                            pruned_ids.len(),
                            protected_expired.len()
                        ),
                        now_ms.to_string(),
                    ],
                )?;
                let remaining = published.len().saturating_sub(pruned_ids.len());
                tx.commit()?;
                Ok((pruned_ids, protected_expired, remaining))
            })
            .await?;

        for id in &pruned_ids {
            let _ = fs::remove_dir_all(backup_root.join("points").join(id));
        }

        Ok(PruneBackupsResponse {
            pruned_ids,
            protected_baseline_ids,
            remaining_published,
        })
    }

    /// Export a self-contained encrypted verifiable offline archive (`.nkbak.zst.enc`) plus
    /// detached plaintext summary manifest (ZERO keys/secrets) to the configured offline dir.
    pub async fn export_offline_archive(
        &self,
        actor_uid: &str,
        backup_id: &str,
        offline_dir_override: Option<&str>,
        rid: &str,
        now_ms: i64,
    ) -> Result<OfflineExportSummaryDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.offline_export", rid)
            .await?;
        let point = self.load_point_dto(backup_id).await?;
        if point.status != "published" {
            return Err(BackupError::InvalidInput(format!(
                "backup '{backup_id}' is not published (status={})",
                point.status
            )));
        }
        let config = self.load_effective_config().await?;
        let keyring = self.keyring_snapshot()?;
        let backup_root = PathBuf::from(&config.backup_dir);
        let offline_root = match offline_dir_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ov) => self.validate_sandboxed_backup_path(ov, "offline_export_dir")?,
            None => PathBuf::from(&config.offline_export_dir),
        };
        let bid_owned = backup_id.to_owned();
        let actor_owned = actor_uid.trim().to_owned();
        let summary =
            tokio::task::spawn_blocking(move || -> Result<OfflineExportSummaryDto, BackupError> {
                export_offline_archive_streaming_v2(
                    &backup_root,
                    &offline_root,
                    &bid_owned,
                    &keyring,
                    &actor_owned,
                    now_ms,
                )
            })
            .await
            .map_err(|e| BackupError::Io(format!("offline export join failed: {e}")))??;

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        self.pool
            .write({
                let s = summary.clone();
                move |conn| {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO backup_offline_exports (
                            export_id, backup_id, baseline_id, format_version, key_version,
                            archive_path, manifest_path, archive_sha256, manifest_sha256,
                            archive_size_bytes, object_count, created_by_uid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            s.export_id,
                            s.backup_id,
                            s.baseline_id,
                            s.format_version,
                            s.key_version,
                            s.archive_path,
                            s.manifest_path,
                            s.archive_sha256,
                            s.manifest_sha256,
                            s.archive_size_bytes,
                            s.object_count as i64,
                            actor,
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'backup.offline_export', 'allowed', ?3, ?4)",
                        params![
                            rid_s,
                            actor,
                            format!(
                                "export={},backup={},sha256={}",
                                s.export_id, s.backup_id, s.archive_sha256
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(())
                }
            })
            .await?;

        Ok(summary)
    }

    /// Resolve offline export paths by `export_id` or explicit paths and verify the encrypted
    /// offline archive using the separate backup key WITHOUT mutating the live DB.
    pub async fn verify_offline_export(
        &self,
        actor_uid: &str,
        export_id_opt: Option<&str>,
        archive_path_opt: Option<&str>,
        manifest_path_opt: Option<&str>,
        rid: &str,
    ) -> Result<OfflineVerifyReportDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.offline_verify", rid)
            .await?;
        let keyring = self.keyring_snapshot()?;
        let (archive_path, manifest_path) = if let Some(eid) =
            export_id_opt.map(str::trim).filter(|s| !s.is_empty())
        {
            let eid_s = eid.to_owned();
            let row: Option<(String, String)> = self
                .pool
                .read(move |conn| {
                    conn.query_row(
                        "SELECT archive_path, manifest_path FROM backup_offline_exports WHERE export_id = ?1",
                        params![eid_s],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(DbError::from)
                })
                .await?;
            let Some((ap, mp)) = row else {
                return Err(BackupError::NotFound(format!(
                    "offline export '{eid}' not found"
                )));
            };
            (PathBuf::from(ap), Some(PathBuf::from(mp)))
        } else if let Some(ap) = archive_path_opt.map(str::trim).filter(|s| !s.is_empty()) {
            let safe_ap = self.validate_sandboxed_backup_path(ap, "archive_path")?;
            let safe_mp = match manifest_path_opt.map(str::trim).filter(|s| !s.is_empty()) {
                Some(mp) => Some(self.validate_sandboxed_backup_path(mp, "manifest_path")?),
                None => None,
            };
            (safe_ap, safe_mp)
        } else {
            return Err(BackupError::InvalidInput(
                "either export_id or archive_path is required".to_owned(),
            ));
        };

        tokio::task::spawn_blocking(move || {
            verify_offline_archive_standalone(&archive_path, manifest_path.as_deref(), &keyring)
        })
        .await
        .map_err(|e| BackupError::Io(format!("offline verify join failed: {e}")))?
    }

    /// Stream-decrypt, authenticate, and extract an offline backup archive (v2 `NKOFFV02` or
    /// legacy v1 JSON) into a sandboxed recovery staging directory with O(1) bounded memory.
    #[allow(clippy::too_many_arguments)]
    pub async fn import_offline_archive(
        &self,
        actor_uid: &str,
        export_id_opt: Option<&str>,
        archive_path_opt: Option<&str>,
        manifest_path_opt: Option<&str>,
        output_dir_opt: Option<&str>,
        rid: &str,
        now_ms: i64,
    ) -> Result<OfflineImportReportDto, BackupError> {
        self.ensure_root_admin(actor_uid, "backup.offline_import", rid)
            .await?;
        let config = self.load_effective_config().await?;
        let keyring = self.keyring_snapshot()?;
        let (archive_path, manifest_path) = if let Some(eid) =
            export_id_opt.map(str::trim).filter(|s| !s.is_empty())
        {
            let eid_s = eid.to_owned();
            let row: Option<(String, String)> = self
                    .pool
                    .read(move |conn| {
                        conn.query_row(
                            "SELECT archive_path, manifest_path FROM backup_offline_exports WHERE export_id = ?1",
                            params![eid_s],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(DbError::from)
                    })
                    .await?;
            let Some((ap, mp)) = row else {
                return Err(BackupError::NotFound(format!(
                    "offline export '{eid}' not found"
                )));
            };
            (PathBuf::from(ap), Some(PathBuf::from(mp)))
        } else if let Some(ap) = archive_path_opt.map(str::trim).filter(|s| !s.is_empty()) {
            let safe_ap = self.validate_sandboxed_backup_path(ap, "archive_path")?;
            let safe_mp = match manifest_path_opt.map(str::trim).filter(|s| !s.is_empty()) {
                Some(mp) => Some(self.validate_sandboxed_backup_path(mp, "manifest_path")?),
                None => None,
            };
            (safe_ap, safe_mp)
        } else {
            return Err(BackupError::InvalidInput(
                "either export_id or archive_path is required".to_owned(),
            ));
        };

        let output_dir = match output_dir_opt.map(str::trim).filter(|s| !s.is_empty()) {
            Some(od) => self.validate_sandboxed_backup_path(od, "output_dir")?,
            None => PathBuf::from(&config.offline_export_dir)
                .join("imported")
                .join(format!("imp_{}", rand_hex(6)?)),
        };

        let report = tokio::task::spawn_blocking(move || {
            import_offline_archive_standalone(
                &archive_path,
                manifest_path.as_deref(),
                &keyring,
                &output_dir,
            )
        })
        .await
        .map_err(|e| BackupError::Io(format!("offline import join failed: {e}")))??;

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let eid_audit = report.export_id.clone();
        let bid_audit = report.backup_id.clone();
        let sha_audit = report.archive_sha256.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'backup.offline_import', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor,
                        format!("export={eid_audit},backup={bid_audit},sha256={sha_audit}"),
                        now_ms.to_string(),
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(report)
    }

    async fn load_point_dto(&self, backup_id: &str) -> Result<BackupRecoveryPointDto, BackupError> {
        let bid = backup_id.trim().to_owned();
        self.pool
            .read(move |conn| {
                let row = conn
                    .query_row(
                        "SELECT backup_id, kind, status, baseline_id, parent_id, format_version,
                                key_version, commit_seq, db_data_version, sqlite_version,
                                auth_generation, object_count, changed_block_count, tombstone_count,
                                compressed_bytes, manifest_sha256, replication_target,
                                replication_verified, missing_objects_json, error_message, local_path,
                                created_by_uid, started_at_ms, finished_at_ms, expires_at_ms
                         FROM backup_recovery_points
                         WHERE backup_id = ?1",
                        params![bid],
                        map_point_row,
                    )
                    .optional()?;
                match row {
                    Some(p) => Ok(Ok(p)),
                    None => Ok(Err(BackupError::NotFound(format!(
                        "backup recovery point '{bid}' not found"
                    )))),
                }
            })
            .await?
    }

    pub(crate) async fn reconstruct_published_backup(
        &self,
        backup_id: &str,
    ) -> Result<ReconstructedBackupBundle, BackupError> {
        let point = self.load_point_dto(backup_id).await?;
        if point.status != "published" {
            return Err(BackupError::InvalidInput(format!(
                "backup '{backup_id}' is not published (status={})",
                point.status
            )));
        }
        let config = self.load_effective_config().await?;
        let keyring = self.keyring_snapshot()?;
        let backup_root = PathBuf::from(&config.backup_dir);
        let bid = backup_id.to_owned();
        let ReconstructedPoint {
            manifest,
            db_bytes,
            blobs,
        } = tokio::task::spawn_blocking(move || {
            reconstruct_point_from_disk(&backup_root, &bid, &keyring)
        })
        .await
        .map_err(|e| BackupError::Io(format!("reconstruct backup join failed: {e}")))??;
        Ok(ReconstructedBackupBundle {
            manifest,
            db_bytes,
            blobs,
        })
    }
}

pub(crate) struct ReconstructedBackupBundle {
    pub(crate) manifest: BackupPointManifest,
    pub(crate) db_bytes: Vec<u8>,
    pub(crate) blobs: Vec<(BackupBlobEntry, Vec<u8>)>,
}

fn self_cwd() -> Result<PathBuf, BackupError> {
    std::env::current_dir().map_err(BackupError::from)
}

/// Stream-export a self-contained encrypted verifiable v2 offline archive (`NKOFFV02`,
/// `nookrel-offline-backup/2`) with O(1) memory — zero full-DB or full-blob Vec residency!
fn export_offline_archive_streaming_v2(
    backup_root: &Path,
    offline_root: &Path,
    backup_id: &str,
    keyring: &MasterKeyRing,
    actor_uid: &str,
    now_ms: i64,
) -> Result<OfflineExportSummaryDto, BackupError> {
    fs::create_dir_all(offline_root)?;

    // 1. Stream-verify full ancestry chain on disk first (O(1) RAM)!
    let report = verify_backup_chain_on_disk(backup_root, backup_id, keyring, None)?;
    if !report.ok {
        return Err(BackupError::VerificationFailed(report.errors.join("; ")));
    }
    let manifest = load_point_manifest(backup_root, backup_id)?;
    let mut point_deks: HashMap<String, [u8; 32]> = HashMap::new();
    for cid in &report.chain_ids {
        let m = load_point_manifest(backup_root, cid)?;
        point_deks.insert(cid.clone(), unwrap_point_dek(&m, keyring)?);
    }

    let export_id = format!("offbak_{}", rand_hex(8)?);
    let key_version = keyring.active_version();
    let master_key = *keyring
        .get(key_version)
        .map_err(|e| BackupError::KeyError(e.to_string()))?;

    let mut offline_dek = [0u8; 32];
    getrandom::fill(&mut offline_dek)
        .map_err(|e| BackupError::Crypto(format!("offline DEK CSPRNG failed: {e}")))?;
    let dek_aad = format!("nookrel:offline:dek:{export_id}:v{key_version}");
    let encrypted_dek_hex = hex_lower(&aead_seal_bytes(
        &master_key,
        dek_aad.as_bytes(),
        &offline_dek,
    )?);
    let payload_aad = format!("nookrel:offline:payload:{export_id}:{backup_id}");

    let header = OfflineStreamEnvelopeHeader {
        format_version: OFFLINE_EXPORT_FORMAT_VERSION_V2.to_owned(),
        export_id: export_id.clone(),
        backup_id: backup_id.to_owned(),
        key_version,
        cipher: "AES-256-GCM".to_owned(),
        compression: "zstd".to_owned(),
        encrypted_dek_hex,
    };
    let header_bytes = serde_json::to_vec(&header)
        .map_err(|e| BackupError::Io(format!("serialize offline v2 header: {e}")))?;
    let header_len = u32::try_from(header_bytes.len())
        .map_err(|_| BackupError::Io("offline v2 header exceeds u32".to_owned()))?;

    let stream_meta = OfflineStreamMetadata {
        export_id: export_id.clone(),
        backup_id: manifest.backup_id.clone(),
        baseline_id: manifest.baseline_id.clone(),
        chain_ids: report.chain_ids.clone(),
        format_version: OFFLINE_EXPORT_FORMAT_VERSION_V2.to_owned(),
        db_total_bytes: manifest.db_total_bytes,
        db_replica_sha256: manifest.db_replica_sha256.clone(),
        blob_count: manifest.file_blobs.len(),
        object_count: manifest.object_count,
        auth_preservation: manifest.auth_preservation.clone(),
        sqlite_runtime: manifest.sqlite_runtime.clone(),
        compensation_state: manifest.compensation_state.clone(),
        created_at_ms: now_ms,
    };
    let meta_bytes = serde_json::to_vec(&stream_meta)
        .map_err(|e| BackupError::Io(format!("serialize offline v2 metadata: {e}")))?;
    let meta_len = u32::try_from(meta_bytes.len())
        .map_err(|_| BackupError::Io("offline v2 metadata exceeds u32".to_owned()))?;

    let archive_filename = format!("{export_id}.nkbak.zst.enc");
    let archive_path = offline_root.join(&archive_filename);
    let tmp_path = offline_root.join(format!(".{archive_filename}.tmp-{}", rand_hex(6)?));

    let write_res = (|| -> Result<(String, u64), BackupError> {
        let out_file = File::create(&tmp_path)?;
        let buf_writer = BufWriter::with_capacity(STREAM_IO_BUF_BYTES, out_file);
        let mut hash_writer = HashingWriter::new(buf_writer);

        hash_writer.write_all(OFFLINE_STREAM_MAGIC)?;
        hash_writer.write_all(&header_len.to_le_bytes())?;
        hash_writer.write_all(&header_bytes)?;

        let aead_writer =
            ChunkedAeadWriter::new(hash_writer, &offline_dek, payload_aad.as_bytes())?;
        let mut zstd_enc = zstd::stream::write::Encoder::new(aead_writer, 3)
            .map_err(|e| BackupError::Io(format!("offline zstd encoder init failed: {e}")))?;

        // Record 1: Metadata JSON
        zstd_enc.write_all(&[OFFLINE_TAG_META])?;
        zstd_enc.write_all(&meta_len.to_le_bytes())?;
        zstd_enc.write_all(&meta_bytes)?;

        // Record 2: SQLite DB replica streamed 64 KiB block by block
        zstd_enc.write_all(&[OFFLINE_TAG_DB])?;
        zstd_enc.write_all(&manifest.db_total_bytes.to_le_bytes())?;
        let mut db_hasher = Sha256::new();
        let mut streamed_db_bytes = 0u64;
        for blk in &manifest.db_blocks {
            let ct = fs::read(backup_root.join(&blk.enc_rel_path))?;
            let pdek = point_deks.get(&blk.stored_in_backup_id).ok_or_else(|| {
                BackupError::KeyError(
                    "missing point DEK during streaming offline export".to_owned(),
                )
            })?;
            let aad = format!(
                "nookrel:backup:obj:{}:blk:{}",
                blk.stored_in_backup_id, blk.block_index
            );
            let z = aead_open_bytes(pdek, aad.as_bytes(), &ct)?;
            let plain = zstd_decompress_bounded(&z, blk.plain_size_bytes + 4096)?;
            db_hasher.update(&plain);
            streamed_db_bytes = streamed_db_bytes.saturating_add(plain.len() as u64);
            zstd_enc.write_all(&plain)?;
        }
        let actual_db_sha = hex_lower(&db_hasher.finalize());
        if streamed_db_bytes != manifest.db_total_bytes
            || actual_db_sha != manifest.db_replica_sha256
        {
            return Err(BackupError::VerificationFailed(
                "DB replica size/checksum mismatch during streaming offline export".to_owned(),
            ));
        }

        // Record 3..N: Immutable blobs streamed with O(1) 64 KiB buffer!
        for blob in &manifest.file_blobs {
            let bmeta = OfflineStreamBlobMeta {
                blake3_hex: blob.blake3_hex.clone(),
                sha256_hex: blob.sha256_hex.clone(),
                size_bytes: blob.size_bytes,
                rel_path: blob.rel_path.clone(),
            };
            let bmeta_bytes = serde_json::to_vec(&bmeta)
                .map_err(|e| BackupError::Io(format!("serialize blob meta: {e}")))?;
            let bmeta_len = u32::try_from(bmeta_bytes.len())
                .map_err(|_| BackupError::Io("blob meta exceeds u32".to_owned()))?;
            let declared_size = blob.size_bytes.max(0) as u64;

            zstd_enc.write_all(&[OFFLINE_TAG_BLOB])?;
            zstd_enc.write_all(&bmeta_len.to_le_bytes())?;
            zstd_enc.write_all(&bmeta_bytes)?;
            zstd_enc.write_all(&declared_size.to_le_bytes())?;

            let enc_path = backup_root.join(&blob.enc_rel_path);
            let pdek = point_deks.get(&blob.stored_in_backup_id).ok_or_else(|| {
                BackupError::KeyError("missing blob DEK during streaming offline export".to_owned())
            })?;
            let aad = format!(
                "nookrel:backup:obj:{}:blob:{}",
                blob.stored_in_backup_id, blob.blake3_hex
            );
            let written = verify_or_decrypt_blob_file(
                &enc_path,
                Some(&blob.enc_sha256),
                &blob.sha256_hex,
                declared_size,
                pdek,
                aad.as_bytes(),
                Some(&mut zstd_enc as &mut dyn Write),
            )?;
            if written != declared_size {
                return Err(BackupError::VerificationFailed(format!(
                    "blob {} byte count mismatch (expected {declared_size}, wrote {written})",
                    blob.blake3_hex
                )));
            }
        }

        // End marker
        let total_records = (1 + manifest.file_blobs.len()) as u64;
        zstd_enc.write_all(&[OFFLINE_TAG_END])?;
        zstd_enc.write_all(&total_records.to_le_bytes())?;

        let aead_writer = zstd_enc
            .finish()
            .map_err(|e| BackupError::Io(format!("offline zstd finish failed: {e}")))?;
        let hash_writer = aead_writer.finish()?;
        let (buf_writer, archive_sha, archive_len) = hash_writer.finish()?;
        let out_file = buf_writer
            .into_inner()
            .map_err(|e| BackupError::Io(format!("flush offline archive failed: {}", e.error())))?;
        out_file.sync_all()?;
        drop(out_file);
        fs::rename(&tmp_path, &archive_path)?;
        Ok((archive_sha, archive_len))
    })();

    let (archive_sha256, archive_size_u64) = match write_res {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    };
    let archive_size_bytes = archive_size_u64 as i64;

    let detached_manifest = OfflineExportManifestDto {
        export_id: export_id.clone(),
        backup_id: manifest.backup_id.clone(),
        baseline_id: manifest.baseline_id.clone(),
        chain_ids: report.chain_ids,
        format_version: OFFLINE_EXPORT_FORMAT_VERSION_V2.to_owned(),
        compression: "zstd".to_owned(),
        cipher: "AES-256-GCM".to_owned(),
        key_version,
        archive_filename,
        archive_sha256: archive_sha256.clone(),
        archive_size_bytes,
        db_replica_sha256: manifest.db_replica_sha256.clone(),
        object_count: manifest.object_count,
        blob_count: manifest.file_blobs.len(),
        auth_preservation: manifest.auth_preservation,
        recovery_instructions: default_recovery_instructions(),
        key_material_embedded: false,
        created_at_ms: now_ms,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&detached_manifest)
        .map_err(|e| BackupError::Io(format!("serialize offline manifest: {e}")))?;
    let manifest_sha256 = sha256_hex(&manifest_bytes);
    let manifest_path = offline_root.join(format!("{export_id}.manifest.json"));
    write_atomic_file(&manifest_path, &manifest_bytes)?;

    Ok(OfflineExportSummaryDto {
        export_id,
        backup_id: backup_id.to_owned(),
        baseline_id: manifest.baseline_id,
        format_version: OFFLINE_EXPORT_FORMAT_VERSION_V2.to_owned(),
        key_version,
        archive_path: archive_path.to_string_lossy().to_string(),
        manifest_path: manifest_path.to_string_lossy().to_string(),
        archive_sha256,
        manifest_sha256,
        archive_size_bytes,
        object_count: manifest.object_count,
        manifest: detached_manifest,
        created_by_uid: actor_uid.to_owned(),
        created_at_ms: now_ms,
    })
}

fn copy_exact_hashing(
    reader: &mut impl Read,
    mut total_bytes: u64,
    mut sink: Option<&mut dyn Write>,
) -> Result<String, BackupError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; STREAM_IO_BUF_BYTES];
    while total_bytes > 0 {
        let to_read = (buf.len() as u64).min(total_bytes) as usize;
        reader.read_exact(&mut buf[..to_read]).map_err(|e| {
            BackupError::VerificationFailed(format!("truncated offline stream payload: {e}"))
        })?;
        hasher.update(&buf[..to_read]);
        if let Some(ref mut w) = sink {
            w.write_all(&buf[..to_read])?;
        }
        total_bytes -= to_read as u64;
    }
    Ok(hex_lower(&hasher.finalize()))
}

struct OfflineStreamOutcome {
    meta: OfflineStreamMetadata,
    key_version: u32,
    archive_sha256: String,
    actual_db_sha256: String,
    verified_blobs: usize,
    errors: Vec<String>,
}

fn process_offline_stream_v2<R: Read>(
    mut hash_reader: HashingReader<R>,
    keyring: &MasterKeyRing,
    extract_dir: Option<&Path>,
) -> Result<OfflineStreamOutcome, BackupError> {
    let mut len_buf = [0u8; 4];
    hash_reader.read_exact(&mut len_buf).map_err(|e| {
        BackupError::VerificationFailed(format!("truncated offline v2 header length: {e}"))
    })?;
    let hdr_len = u32::from_le_bytes(len_buf) as usize;
    if hdr_len == 0 || hdr_len > MAX_OFFLINE_HEADER_BYTES {
        return Err(BackupError::VerificationFailed(format!(
            "invalid offline v2 header length: {hdr_len}"
        )));
    }
    let mut hdr_bytes = vec![0u8; hdr_len];
    hash_reader.read_exact(&mut hdr_bytes).map_err(|e| {
        BackupError::VerificationFailed(format!("truncated offline v2 header: {e}"))
    })?;
    let header: OfflineStreamEnvelopeHeader = serde_json::from_slice(&hdr_bytes).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt offline v2 header JSON: {e}"))
    })?;

    let mut errors = Vec::new();
    if header.format_version != OFFLINE_EXPORT_FORMAT_VERSION_V2 {
        errors.push(format!(
            "unsupported offline v2 format_version '{}'",
            header.format_version
        ));
    }

    let master_key = keyring
        .get(header.key_version)
        .map_err(|e| BackupError::KeyError(e.to_string()))?;
    let dek_aad = format!(
        "nookrel:offline:dek:{}:v{}",
        header.export_id, header.key_version
    );
    let dek_ct = decode_hex(&header.encrypted_dek_hex)?;
    let dek_vec = aead_open_bytes(master_key, dek_aad.as_bytes(), &dek_ct)?;
    let dek: [u8; 32] = dek_vec
        .try_into()
        .map_err(|_| BackupError::Crypto("invalid unwrapped offline DEK length".to_owned()))?;

    let payload_aad = format!(
        "nookrel:offline:payload:{}:{}",
        header.export_id, header.backup_id
    );
    let mut aead_magic = [0u8; 8];
    hash_reader
        .read_exact(&mut aead_magic)
        .map_err(|e| BackupError::Crypto(format!("truncated offline v2 AEAD stream magic: {e}")))?;
    if &aead_magic != STREAM_BLOB_MAGIC {
        return Err(BackupError::Crypto(
            "invalid offline v2 AEAD stream magic".to_owned(),
        ));
    }
    let aead_reader =
        ChunkedAeadReader::new_after_magic(hash_reader, &dek, payload_aad.as_bytes())?;
    let mut decoder = zstd::stream::read::Decoder::new(aead_reader)
        .map_err(|e| BackupError::Crypto(format!("offline v2 zstd decode init failed: {e}")))?;

    // 1. Read metadata record
    let mut tag = [0u8; 1];
    decoder
        .read_exact(&mut tag)
        .map_err(|e| BackupError::Crypto(format!("offline v2 read meta tag failed: {e}")))?;
    if tag[0] != OFFLINE_TAG_META {
        return Err(BackupError::VerificationFailed(format!(
            "expected offline metadata tag {:#x}, got {:#x}",
            OFFLINE_TAG_META, tag[0]
        )));
    }
    let mut mlen_buf = [0u8; 4];
    decoder
        .read_exact(&mut mlen_buf)
        .map_err(|e| BackupError::Crypto(format!("offline v2 read meta len failed: {e}")))?;
    let mlen = u32::from_le_bytes(mlen_buf) as usize;
    if mlen == 0 || mlen > MAX_OFFLINE_META_BYTES {
        return Err(BackupError::VerificationFailed(format!(
            "invalid offline v2 metadata size: {mlen}"
        )));
    }
    let mut mbytes = vec![0u8; mlen];
    decoder
        .read_exact(&mut mbytes)
        .map_err(|e| BackupError::Crypto(format!("offline v2 read meta body failed: {e}")))?;
    let meta: OfflineStreamMetadata = serde_json::from_slice(&mbytes).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt offline v2 metadata JSON: {e}"))
    })?;
    if meta.export_id != header.export_id || meta.backup_id != header.backup_id {
        errors.push("offline v2 metadata export_id/backup_id mismatch with envelope".to_owned());
    }

    if let Some(dir) = extract_dir {
        fs::create_dir_all(dir.join("blobs"))?;
    }

    // 2. Stream SQLite DB replica (O(1) 64 KiB buffer!)
    decoder
        .read_exact(&mut tag)
        .map_err(|e| BackupError::Crypto(format!("offline v2 read db tag failed: {e}")))?;
    if tag[0] != OFFLINE_TAG_DB {
        return Err(BackupError::VerificationFailed(
            "missing offline v2 DB replica record".to_owned(),
        ));
    }
    let mut db_len_buf = [0u8; 8];
    decoder
        .read_exact(&mut db_len_buf)
        .map_err(|e| BackupError::Crypto(format!("offline v2 read db length failed: {e}")))?;
    let db_len = u64::from_le_bytes(db_len_buf);
    if db_len != meta.db_total_bytes {
        errors.push(format!(
            "db_total_bytes mismatch (meta {}, stream {db_len})",
            meta.db_total_bytes
        ));
    }

    let actual_db_sha256 = if let Some(dir) = extract_dir {
        let db_dst = dir.join("db_replica.sqlite");
        let db_tmp = dir.join(format!(".db_replica.sqlite.tmp-{}", rand_hex(6)?));
        let mut f = BufWriter::with_capacity(STREAM_IO_BUF_BYTES, File::create(&db_tmp)?);
        let sha = copy_exact_hashing(&mut decoder, db_len, Some(&mut f as &mut dyn Write))?;
        let inner = f
            .into_inner()
            .map_err(|e| BackupError::Io(format!("flush extracted db failed: {}", e.error())))?;
        inner.sync_all()?;
        drop(inner);
        fs::rename(&db_tmp, &db_dst)?;
        sha
    } else {
        copy_exact_hashing(&mut decoder, db_len, None)?
    };

    if actual_db_sha256 != meta.db_replica_sha256 {
        errors.push(format!(
            "db_replica_sha256 mismatch (declared {}, computed {actual_db_sha256})",
            meta.db_replica_sha256
        ));
    }

    // 3. Stream every immutable blob record (O(1) 64 KiB buffer!)
    let mut verified_blobs = 0usize;
    let mut seen_blobs = 0usize;
    loop {
        decoder
            .read_exact(&mut tag)
            .map_err(|e| BackupError::Crypto(format!("offline v2 read record tag failed: {e}")))?;
        if tag[0] == OFFLINE_TAG_END {
            let mut end_cnt_buf = [0u8; 8];
            decoder
                .read_exact(&mut end_cnt_buf)
                .map_err(|e| BackupError::Crypto(format!("offline v2 read end count: {e}")))?;
            let expected_records = u64::from_le_bytes(end_cnt_buf);
            if expected_records != (1 + seen_blobs) as u64 {
                errors.push(format!(
                    "offline v2 record count mismatch (end {}, seen {})",
                    expected_records,
                    1 + seen_blobs
                ));
            }
            break;
        }
        if tag[0] != OFFLINE_TAG_BLOB {
            return Err(BackupError::VerificationFailed(format!(
                "unexpected offline v2 record tag {:#x}",
                tag[0]
            )));
        }
        let mut blen_buf = [0u8; 4];
        decoder
            .read_exact(&mut blen_buf)
            .map_err(|e| BackupError::Crypto(format!("offline v2 read blob meta len: {e}")))?;
        let blen = u32::from_le_bytes(blen_buf) as usize;
        if blen == 0 || blen > MAX_OFFLINE_HEADER_BYTES {
            return Err(BackupError::VerificationFailed(format!(
                "invalid offline v2 blob meta size: {blen}"
            )));
        }
        let mut bbytes = vec![0u8; blen];
        decoder
            .read_exact(&mut bbytes)
            .map_err(|e| BackupError::Crypto(format!("offline v2 read blob meta: {e}")))?;
        let bmeta: OfflineStreamBlobMeta = serde_json::from_slice(&bbytes).map_err(|e| {
            BackupError::VerificationFailed(format!("corrupt offline v2 blob meta: {e}"))
        })?;
        let mut bsize_buf = [0u8; 8];
        decoder
            .read_exact(&mut bsize_buf)
            .map_err(|e| BackupError::Crypto(format!("offline v2 read blob size: {e}")))?;
        let bsize = u64::from_le_bytes(bsize_buf);
        seen_blobs += 1;

        let actual_blob_sha = if let Some(dir) = extract_dir {
            let safe_rel = validate_safe_rel_path(&bmeta.rel_path)
                .map_err(|e| BackupError::VerificationFailed(format!("unsafe blob path: {e}")))?;
            let blob_dst = dir.join("blobs").join(safe_rel);
            if let Some(parent) = blob_dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let blob_tmp = blob_dst.with_file_name(format!(
                ".{}.tmp-{}",
                blob_dst
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("blob"),
                rand_hex(6)?
            ));
            let mut f = BufWriter::with_capacity(STREAM_IO_BUF_BYTES, File::create(&blob_tmp)?);
            let sha = copy_exact_hashing(&mut decoder, bsize, Some(&mut f as &mut dyn Write))?;
            let inner = f.into_inner().map_err(|e| {
                BackupError::Io(format!("flush extracted blob failed: {}", e.error()))
            })?;
            inner.sync_all()?;
            drop(inner);
            fs::rename(&blob_tmp, &blob_dst)?;
            sha
        } else {
            copy_exact_hashing(&mut decoder, bsize, None)?
        };

        if actual_blob_sha != bmeta.sha256_hex {
            errors.push(format!("blob {} sha256 mismatch", bmeta.blake3_hex));
        } else {
            verified_blobs += 1;
        }
    }

    if seen_blobs != meta.blob_count {
        errors.push(format!(
            "offline v2 blob count mismatch (declared {}, streamed {seen_blobs})",
            meta.blob_count
        ));
    }

    let mut trailing = [0u8; 1];
    if decoder
        .read(&mut trailing)
        .map_err(|e| BackupError::Crypto(format!("offline v2 trailing read failed: {e}")))?
        != 0
    {
        return Err(BackupError::Crypto(
            "unexpected trailing plaintext bytes in offline v2 stream".to_owned(),
        ));
    }
    let buf_reader = decoder.finish();
    if !buf_reader.buffer().is_empty() {
        return Err(BackupError::Crypto(
            "unexpected trailing zstd buffer bytes in offline v2 stream".to_owned(),
        ));
    }
    let mut aead_reader = buf_reader.into_inner();
    aead_reader.finish_verify_eof()?;
    let (archive_sha256, _) = aead_reader.into_inner().finalize_sha256();

    Ok(OfflineStreamOutcome {
        meta,
        key_version: header.key_version,
        archive_sha256,
        actual_db_sha256,
        verified_blobs,
        errors,
    })
}

fn check_detached_offline_manifest(
    manifest_path: Option<&Path>,
    archive_sha256: &str,
    errors: &mut Vec<String>,
) -> Result<usize, BackupError> {
    let Some(mp) = manifest_path else {
        return Ok(0);
    };
    let m_bytes = fs::read(mp)
        .map_err(|e| BackupError::NotFound(format!("offline manifest unreadable: {e}")))?;
    let m_text = String::from_utf8_lossy(&m_bytes);
    if m_text.contains("master_key") || m_text.contains("plaintext_dek") {
        errors.push("forbidden key material detected in detached manifest".to_owned());
    }
    let m: OfflineExportManifestDto = serde_json::from_slice(&m_bytes)
        .map_err(|e| BackupError::VerificationFailed(format!("invalid manifest JSON: {e}")))?;
    if m.archive_sha256 != archive_sha256 {
        errors.push(format!(
            "archive_sha256 mismatch (manifest {}, actual {})",
            m.archive_sha256, archive_sha256
        ));
    }
    if m.key_material_embedded {
        errors.push("manifest reports embedded key material".to_owned());
    }
    Ok(m.object_count)
}

/// Standalone offline archive verifier using ONLY the separate backup master keyring
/// (zero live DB dependency!). Supports streaming v2 (`NKOFFV02`, O(1) RAM) AND legacy v1 JSON!
pub fn verify_offline_archive_standalone(
    archive_path: &Path,
    manifest_path: Option<&Path>,
    keyring: &MasterKeyRing,
) -> Result<OfflineVerifyReportDto, BackupError> {
    let file = File::open(archive_path)
        .map_err(|e| BackupError::NotFound(format!("offline archive unreadable: {e}")))?;
    let mut hash_reader = HashingReader::new(BufReader::with_capacity(STREAM_IO_BUF_BYTES, file));
    let mut magic = [0u8; 8];
    let mut magic_len = 0usize;
    while magic_len < magic.len() {
        let n = hash_reader.read(&mut magic[magic_len..])?;
        if n == 0 {
            break;
        }
        magic_len += n;
    }

    if magic_len == OFFLINE_STREAM_MAGIC.len() && &magic == OFFLINE_STREAM_MAGIC {
        let mut outcome = process_offline_stream_v2(hash_reader, keyring, None)?;
        let manifest_obj_count = check_detached_offline_manifest(
            manifest_path,
            &outcome.archive_sha256,
            &mut outcome.errors,
        )?;
        return Ok(OfflineVerifyReportDto {
            ok: outcome.errors.is_empty(),
            export_id: outcome.meta.export_id,
            backup_id: outcome.meta.backup_id,
            format_version: outcome.meta.format_version,
            key_version: outcome.key_version,
            archive_sha256: outcome.archive_sha256,
            db_replica_sha256: outcome.actual_db_sha256,
            verified_blobs: outcome.verified_blobs,
            object_count: if manifest_obj_count > 0 {
                manifest_obj_count
            } else if outcome.meta.object_count > 0 {
                outcome.meta.object_count
            } else {
                outcome.verified_blobs + 1
            },
            key_material_embedded: false,
            errors: outcome.errors,
        });
    }

    // Legacy v1 JSON envelope fallback (100% backward compatibility)
    drop(hash_reader);
    let archive_bytes = fs::read(archive_path)
        .map_err(|e| BackupError::NotFound(format!("offline archive unreadable: {e}")))?;
    let archive_sha256 = sha256_hex(&archive_bytes);
    let mut errors = Vec::new();
    let manifest_obj_count =
        check_detached_offline_manifest(manifest_path, &archive_sha256, &mut errors)?;

    let envelope: OfflineArchiveEnvelope = serde_json::from_slice(&archive_bytes).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt offline archive envelope: {e}"))
    })?;
    if envelope.format_version != OFFLINE_EXPORT_FORMAT_VERSION {
        errors.push(format!(
            "unsupported offline format_version '{}'",
            envelope.format_version
        ));
    }

    let master_key = keyring
        .get(envelope.key_version)
        .map_err(|e| BackupError::KeyError(e.to_string()))?;
    let dek_aad = format!(
        "nookrel:offline:dek:{}:v{}",
        envelope.export_id, envelope.key_version
    );
    let dek_ct = decode_hex(&envelope.encrypted_dek_hex)?;
    let dek_vec = aead_open_bytes(master_key, dek_aad.as_bytes(), &dek_ct)?;
    let dek: [u8; 32] = dek_vec
        .try_into()
        .map_err(|_| BackupError::Crypto("invalid unwrapped offline DEK length".to_owned()))?;

    let payload_aad = format!(
        "nookrel:offline:payload:{}:{}",
        envelope.export_id, envelope.backup_id
    );
    let ct = decode_base64(&envelope.ciphertext_b64)
        .map_err(|e| BackupError::VerificationFailed(format!("invalid archive base64: {e}")))?;
    let compressed = aead_open_bytes(&dek, payload_aad.as_bytes(), &ct)?;
    let plain = zstd_decompress_bounded(&compressed, MAX_OFFLINE_DECOMPRESSED_BYTES)?;
    let payload: OfflineBundlePayload = serde_json::from_slice(&plain).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt decrypted offline payload: {e}"))
    })?;

    let db_bytes = decode_base64(&payload.db_replica_b64)
        .map_err(|e| BackupError::VerificationFailed(format!("invalid db base64: {e}")))?;
    let actual_db_sha = sha256_hex(&db_bytes);
    if actual_db_sha != payload.db_replica_sha256 {
        errors.push(format!(
            "db_replica_sha256 mismatch (declared {}, computed {})",
            payload.db_replica_sha256, actual_db_sha
        ));
    }

    let mut verified_blobs = 0usize;
    for b in &payload.blobs {
        match decode_base64(&b.content_b64) {
            Ok(bytes) => {
                let actual = sha256_hex(&bytes);
                if actual != b.sha256_hex {
                    errors.push(format!("blob {} sha256 mismatch", b.blake3_hex));
                } else {
                    verified_blobs += 1;
                }
            }
            Err(e) => errors.push(format!("blob {} decode failed: {e}", b.blake3_hex)),
        }
    }

    Ok(OfflineVerifyReportDto {
        ok: errors.is_empty(),
        export_id: payload.export_id,
        backup_id: payload.backup_id,
        format_version: payload.format_version,
        key_version: envelope.key_version,
        archive_sha256,
        db_replica_sha256: actual_db_sha,
        verified_blobs,
        object_count: if manifest_obj_count > 0 {
            manifest_obj_count
        } else {
            verified_blobs + 1
        },
        key_material_embedded: false,
        errors,
    })
}

/// Standalone streaming offline archive importer (supports both v2 `NKOFFV02` with O(1) RAM
/// and legacy v1 JSON archives). Extracts verified `db_replica.sqlite` and `blobs/` into `output_dir`.
pub fn import_offline_archive_standalone(
    archive_path: &Path,
    manifest_path: Option<&Path>,
    keyring: &MasterKeyRing,
    output_dir: &Path,
) -> Result<OfflineImportReportDto, BackupError> {
    let file = File::open(archive_path)
        .map_err(|e| BackupError::NotFound(format!("offline archive unreadable: {e}")))?;
    let mut hash_reader = HashingReader::new(BufReader::with_capacity(STREAM_IO_BUF_BYTES, file));
    let mut magic = [0u8; 8];
    let mut magic_len = 0usize;
    while magic_len < magic.len() {
        let n = hash_reader.read(&mut magic[magic_len..])?;
        if n == 0 {
            break;
        }
        magic_len += n;
    }

    if magic_len == OFFLINE_STREAM_MAGIC.len() && &magic == OFFLINE_STREAM_MAGIC {
        let mut outcome = process_offline_stream_v2(hash_reader, keyring, Some(output_dir))?;
        let _ = check_detached_offline_manifest(
            manifest_path,
            &outcome.archive_sha256,
            &mut outcome.errors,
        )?;
        if !outcome.errors.is_empty() {
            let _ = fs::remove_dir_all(output_dir);
            return Err(BackupError::VerificationFailed(outcome.errors.join("; ")));
        }
        return Ok(OfflineImportReportDto {
            ok: true,
            export_id: outcome.meta.export_id,
            backup_id: outcome.meta.backup_id,
            baseline_id: outcome.meta.baseline_id,
            format_version: outcome.meta.format_version,
            key_version: outcome.key_version,
            archive_sha256: outcome.archive_sha256,
            db_replica_sha256: outcome.actual_db_sha256,
            db_replica_path: output_dir
                .join("db_replica.sqlite")
                .to_string_lossy()
                .to_string(),
            blobs_dir: output_dir.join("blobs").to_string_lossy().to_string(),
            imported_blobs: outcome.verified_blobs,
        });
    }

    // Legacy v1 JSON envelope fallback
    drop(hash_reader);
    let archive_bytes = fs::read(archive_path)
        .map_err(|e| BackupError::NotFound(format!("offline archive unreadable: {e}")))?;
    let archive_sha256 = sha256_hex(&archive_bytes);
    let mut errors = Vec::new();
    let _ = check_detached_offline_manifest(manifest_path, &archive_sha256, &mut errors)?;
    let envelope: OfflineArchiveEnvelope = serde_json::from_slice(&archive_bytes).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt offline archive envelope: {e}"))
    })?;
    if envelope.format_version != OFFLINE_EXPORT_FORMAT_VERSION {
        errors.push(format!(
            "unsupported offline format_version '{}'",
            envelope.format_version
        ));
    }
    let master_key = keyring
        .get(envelope.key_version)
        .map_err(|e| BackupError::KeyError(e.to_string()))?;
    let dek_aad = format!(
        "nookrel:offline:dek:{}:v{}",
        envelope.export_id, envelope.key_version
    );
    let dek_ct = decode_hex(&envelope.encrypted_dek_hex)?;
    let dek_vec = aead_open_bytes(master_key, dek_aad.as_bytes(), &dek_ct)?;
    let dek: [u8; 32] = dek_vec
        .try_into()
        .map_err(|_| BackupError::Crypto("invalid unwrapped offline DEK length".to_owned()))?;
    let payload_aad = format!(
        "nookrel:offline:payload:{}:{}",
        envelope.export_id, envelope.backup_id
    );
    let ct = decode_base64(&envelope.ciphertext_b64)
        .map_err(|e| BackupError::VerificationFailed(format!("invalid archive base64: {e}")))?;
    let compressed = aead_open_bytes(&dek, payload_aad.as_bytes(), &ct)?;
    let plain = zstd_decompress_bounded(&compressed, MAX_OFFLINE_DECOMPRESSED_BYTES)?;
    let payload: OfflineBundlePayload = serde_json::from_slice(&plain).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt decrypted offline payload: {e}"))
    })?;

    let db_bytes = decode_base64(&payload.db_replica_b64)
        .map_err(|e| BackupError::VerificationFailed(format!("invalid db base64: {e}")))?;
    let actual_db_sha = sha256_hex(&db_bytes);
    if actual_db_sha != payload.db_replica_sha256 {
        errors.push(format!(
            "db_replica_sha256 mismatch (declared {}, computed {})",
            payload.db_replica_sha256, actual_db_sha
        ));
    }
    if !errors.is_empty() {
        return Err(BackupError::VerificationFailed(errors.join("; ")));
    }

    fs::create_dir_all(output_dir.join("blobs"))?;
    let db_dst = output_dir.join("db_replica.sqlite");
    write_atomic_file(&db_dst, &db_bytes)?;
    let mut imported_blobs = 0usize;
    for b in &payload.blobs {
        let bytes = decode_base64(&b.content_b64)
            .map_err(|e| BackupError::VerificationFailed(format!("blob decode failed: {e}")))?;
        if sha256_hex(&bytes) != b.sha256_hex {
            let _ = fs::remove_dir_all(output_dir);
            return Err(BackupError::VerificationFailed(format!(
                "blob {} sha256 mismatch",
                b.blake3_hex
            )));
        }
        let safe_rel = validate_safe_rel_path(&b.rel_path)
            .map_err(|e| BackupError::VerificationFailed(format!("unsafe blob path: {e}")))?;
        write_atomic_file(&output_dir.join("blobs").join(safe_rel), &bytes)?;
        imported_blobs += 1;
    }

    Ok(OfflineImportReportDto {
        ok: true,
        export_id: payload.export_id,
        backup_id: payload.backup_id,
        baseline_id: payload.baseline_id,
        format_version: payload.format_version,
        key_version: envelope.key_version,
        archive_sha256,
        db_replica_sha256: actual_db_sha,
        db_replica_path: db_dst.to_string_lossy().to_string(),
        blobs_dir: output_dir.join("blobs").to_string_lossy().to_string(),
        imported_blobs,
    })
}

fn read_chunk_full(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

#[allow(clippy::too_many_arguments)]
fn execute_streaming_backup_blocking(
    backup_id: &str,
    kind: BackupKind,
    baseline_id: &str,
    parent_id: Option<&str>,
    parent_manifest: Option<&BackupPointManifest>,
    backup_root: &Path,
    point_dir: &Path,
    replica_path: &Path,
    blobs_base: &Path,
    replica_meta: ReplicaInspection,
    replication_target: &str,
    require_replication: bool,
    key_version: u32,
    master_key: &[u8; 32],
    keyring: &MasterKeyRing,
    actor_uid: &str,
    now_ms: i64,
    fault: BackupFaultInjection,
) -> Result<PublishedPointInfo, (BackupError, Vec<String>)> {
    // 3b. Validate every referenced blob exists and matches SHA-256 via O(1) streaming hash
    //     (ZERO full-blob Vec<u8> residency in RAM!).
    let mut verified_blob_paths: HashMap<String, PathBuf> =
        HashMap::with_capacity(replica_meta.referenced_blobs.len());
    let mut missing_objects: Vec<String> = Vec::new();
    for (idx, b) in replica_meta.referenced_blobs.iter().enumerate() {
        if fault == BackupFaultInjection::DropFirstBlob && idx == 0 {
            missing_objects.push(format!(
                "file_blob:{} (fault_injected_missing)",
                b.blake3_hex
            ));
            continue;
        }
        match validate_safe_rel_path(&b.rel_path) {
            Ok(safe_rel) => {
                let p = blobs_base.join(safe_rel);
                match sha256_file_streaming(&p) {
                    Ok((actual_sha, _)) => {
                        if actual_sha != b.sha256_hex {
                            missing_objects.push(format!(
                                "file_blob:{} (checksum_mismatch_on_disk)",
                                b.blake3_hex
                            ));
                        } else {
                            verified_blob_paths.insert(b.blake3_hex.clone(), p);
                        }
                    }
                    Err(e) => {
                        missing_objects.push(format!("file_blob:{} ({e})", b.blake3_hex));
                    }
                }
            }
            Err(e) => {
                missing_objects.push(format!("file_blob:{} ({e})", b.blake3_hex));
            }
        }
    }
    if !missing_objects.is_empty() {
        return Err((
            BackupError::VerificationFailed(format!(
                "missing or corrupt referenced objects: {}",
                missing_objects.join(", ")
            )),
            missing_objects,
        ));
    }

    // 4. Generate per-point random 256-bit DEK and envelope-wrap using separate backup master key!
    let mut dek = [0u8; 32];
    getrandom::fill(&mut dek).map_err(|e| {
        (
            BackupError::Crypto(format!("DEK CSPRNG failed: {e}")),
            Vec::new(),
        )
    })?;
    let dek_aad = format!("nookrel:backup:dek:{backup_id}:v{key_version}");
    let encrypted_dek_hex = hex_lower(
        &aead_seal_bytes(master_key, dek_aad.as_bytes(), &dek).map_err(|e| (e, Vec::new()))?,
    );

    let parent_blocks_by_idx: HashMap<usize, &BackupBlockEntry> = parent_manifest
        .map(|pm| pm.db_blocks.iter().map(|b| (b.block_index, b)).collect())
        .unwrap_or_default();
    let parent_blobs_by_b3: HashMap<&str, &BackupBlobEntry> = parent_manifest
        .map(|pm| {
            pm.file_blobs
                .iter()
                .map(|b| (b.blake3_hex.as_str(), b))
                .collect()
        })
        .unwrap_or_default();

    fs::create_dir_all(point_dir.join("blocks")).map_err(|e| (BackupError::from(e), Vec::new()))?;
    fs::create_dir_all(point_dir.join("blobs")).map_err(|e| (BackupError::from(e), Vec::new()))?;

    // 5. Stream DB replica in fixed 64 KiB blocks (ZERO full-replica RAM read!).
    let mut replica_file =
        File::open(replica_path).map_err(|e| (BackupError::from(e), Vec::new()))?;
    let mut db_total_bytes = 0u64;
    let mut db_replica_hasher = Sha256::new();
    let mut block_buf = vec![0u8; DEFAULT_BACKUP_BLOCK_SIZE_BYTES];
    let mut db_blocks = Vec::new();
    let mut changed_blocks = Vec::new();
    let mut compressed_bytes_total = 0i64;
    let mut block_index = 0usize;

    loop {
        let n = read_chunk_full(&mut replica_file, &mut block_buf)
            .map_err(|e| (BackupError::from(e), Vec::new()))?;
        if n == 0 {
            break;
        }
        let chunk = &block_buf[..n];
        db_total_bytes = db_total_bytes.saturating_add(n as u64);
        db_replica_hasher.update(chunk);

        let plain_sha = sha256_hex(chunk);
        if kind == BackupKind::Incremental
            && let Some(prev) = parent_blocks_by_idx.get(&block_index)
            && prev.plain_sha256 == plain_sha
            && prev.plain_size_bytes == n
        {
            db_blocks.push((*prev).clone());
            block_index += 1;
            continue;
        }

        let zstd_bytes = zstd_compress(chunk).map_err(|e| (e, Vec::new()))?;
        let obj_aad = format!("nookrel:backup:obj:{backup_id}:blk:{block_index}");
        let mut enc =
            aead_seal_bytes(&dek, obj_aad.as_bytes(), &zstd_bytes).map_err(|e| (e, Vec::new()))?;
        let enc_rel = format!("points/{backup_id}/blocks/{block_index:06}.blk.zst.enc");
        let enc_sha = sha256_hex(&enc);
        let enc_len = enc.len();
        if fault == BackupFaultInjection::CorruptFirstBlock
            && block_index == 0
            && let Some(b) = enc.last_mut()
        {
            *b ^= 0xff;
        }
        write_atomic_file(&backup_root.join(&enc_rel), &enc).map_err(|e| (e, Vec::new()))?;
        compressed_bytes_total += enc_len as i64;
        changed_blocks.push(block_index);
        db_blocks.push(BackupBlockEntry {
            block_index,
            plain_sha256: plain_sha,
            plain_size_bytes: n,
            stored_in_backup_id: backup_id.to_owned(),
            enc_rel_path: enc_rel,
            enc_sha256: enc_sha,
            enc_size_bytes: enc_len,
            key_version,
        });
        block_index += 1;
    }
    drop(replica_file);
    let db_replica_sha256 = hex_lower(&db_replica_hasher.finalize());

    // 6. Stream new immutable file blobs through Zstd + chunked AES-256-GCM (`NKSTRM01`, O(1) RAM);
    //    compute explicit tombstones for deleted blocks/blobs!
    let mut file_blobs = Vec::new();
    let mut newly_stored_blobs = Vec::new();
    let mut cur_blob_keys: HashSet<String> = HashSet::new();

    for b in &replica_meta.referenced_blobs {
        cur_blob_keys.insert(b.blake3_hex.clone());
        if kind == BackupKind::Incremental
            && let Some(prev) = parent_blobs_by_b3.get(b.blake3_hex.as_str())
        {
            file_blobs.push((*prev).clone());
            continue;
        }
        let src_path = verified_blob_paths.get(&b.blake3_hex).ok_or_else(|| {
            (
                BackupError::VerificationFailed(format!(
                    "verified blob path missing: {}",
                    b.blake3_hex
                )),
                vec![b.blake3_hex.clone()],
            )
        })?;
        let obj_aad = format!("nookrel:backup:obj:{backup_id}:blob:{}", b.blake3_hex);
        let enc_rel = format!("points/{backup_id}/blobs/{}.blob.zst.enc", b.blake3_hex);
        let enc_dst = backup_root.join(&enc_rel);
        let (enc_sha, enc_len) = encrypt_blob_file_streaming(
            src_path,
            &enc_dst,
            &b.sha256_hex,
            &dek,
            obj_aad.as_bytes(),
        )
        .map_err(|e| (e, vec![b.blake3_hex.clone()]))?;

        compressed_bytes_total += enc_len as i64;
        newly_stored_blobs.push(b.blake3_hex.clone());
        file_blobs.push(BackupBlobEntry {
            blake3_hex: b.blake3_hex.clone(),
            sha256_hex: b.sha256_hex.clone(),
            size_bytes: b.size_bytes,
            rel_path: b.rel_path.clone(),
            stored_in_backup_id: backup_id.to_owned(),
            enc_rel_path: enc_rel,
            enc_sha256: enc_sha,
            enc_size_bytes: enc_len,
            key_version,
        });
    }

    let mut tombstones = Vec::new();
    if let Some(pm) = parent_manifest {
        if db_blocks.len() < pm.db_blocks.len() {
            for idx in db_blocks.len()..pm.db_blocks.len() {
                tombstones.push(BackupTombstoneEntry {
                    object_kind: "db_block".to_owned(),
                    object_key: idx.to_string(),
                    previous_backup_id: pm.backup_id.clone(),
                });
            }
        }
        for pb in &pm.file_blobs {
            if !cur_blob_keys.contains(&pb.blake3_hex) {
                tombstones.push(BackupTombstoneEntry {
                    object_kind: "file_blob".to_owned(),
                    object_key: pb.blake3_hex.clone(),
                    previous_backup_id: pm.backup_id.clone(),
                });
            }
        }
    }

    let object_count = db_blocks.len() + file_blobs.len();
    let manifest = BackupPointManifest {
        backup_id: backup_id.to_owned(),
        kind: kind.as_str().to_owned(),
        baseline_id: baseline_id.to_owned(),
        parent_id: parent_id.map(str::to_owned),
        format_version: BACKUP_FORMAT_VERSION.to_owned(),
        compression: "zstd".to_owned(),
        cipher: "AES-256-GCM".to_owned(),
        key_version,
        encrypted_dek_hex,
        block_size_bytes: DEFAULT_BACKUP_BLOCK_SIZE_BYTES,
        db_total_bytes,
        db_total_blocks: db_blocks.len(),
        db_replica_sha256,
        commit_seq: replica_meta.commit_seq,
        db_data_version: replica_meta.db_data_version,
        logical_timestamp_ms: now_ms,
        sqlite_runtime: replica_meta.sqlite_runtime.clone(),
        auth_preservation: replica_meta.auth_preservation.clone(),
        compensation_state: replica_meta.compensation_state.clone(),
        table_row_counts: replica_meta.table_row_counts.clone(),
        db_blocks,
        changed_blocks: changed_blocks.clone(),
        file_blobs,
        newly_stored_blobs,
        tombstones: tombstones.clone(),
        missing_objects: Vec::new(),
        object_count,
        recovery_instructions: default_recovery_instructions(),
        created_by_uid: actor_uid.to_owned(),
        created_at_ms: now_ms,
    };

    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| {
        (
            BackupError::Io(format!("serialize manifest: {e}")),
            Vec::new(),
        )
    })?;
    let manifest_sha256 = sha256_hex(&manifest_bytes);
    write_atomic_file(&point_dir.join("manifest.json"), &manifest_bytes)
        .map_err(|e| (e, Vec::new()))?;
    write_atomic_file(
        &point_dir.join("manifest.sha256"),
        manifest_sha256.as_bytes(),
    )
    .map_err(|e| (e, Vec::new()))?;

    // 7. PRE-PUBLISH GATE 1: Full-chain streaming decrypt + decompress + checksum verification!
    let verify_report = verify_backup_chain_on_disk(backup_root, backup_id, keyring, None)
        .map_err(|e| (e, Vec::new()))?;
    if !verify_report.ok {
        return Err((
            BackupError::VerificationFailed(verify_report.errors.join("; ")),
            verify_report.errors,
        ));
    }

    // 8. PRE-PUBLISH GATE 2: Independent media streaming replication (if configured or required)!
    let mut replication_verified = false;
    if fault == BackupFaultInjection::FailReplication {
        return Err((
            BackupError::ReplicationFailed(
                "injected independent media replication failure".to_owned(),
            ),
            Vec::new(),
        ));
    }
    if !replication_target.is_empty() {
        let target_root = PathBuf::from(replication_target);
        replicate_chain_to_independent_media(backup_root, &target_root, &verify_report.chain_ids)
            .map_err(|e| (e, Vec::new()))?;
        let rep_verify = verify_backup_chain_on_disk(&target_root, backup_id, keyring, None)
            .map_err(|e| (e, Vec::new()))?;
        if !rep_verify.ok {
            return Err((
                BackupError::ReplicationFailed(format!(
                    "independent media verification failed: {}",
                    rep_verify.errors.join("; ")
                )),
                rep_verify.errors,
            ));
        }
        replication_verified = true;
    } else if require_replication {
        return Err((
            BackupError::ReplicationFailed(
                "replication_target_dir is required by policy but not configured".to_owned(),
            ),
            Vec::new(),
        ));
    }

    Ok(PublishedPointInfo {
        commit_seq: replica_meta.commit_seq,
        db_data_version: replica_meta.db_data_version,
        sqlite_version: replica_meta.sqlite_runtime.sqlite_version,
        auth_generation: replica_meta.auth_preservation.auth_generation,
        object_count,
        changed_block_count: changed_blocks.len(),
        tombstone_count: tombstones.len(),
        compressed_bytes: compressed_bytes_total,
        manifest_sha256,
        replication_verified,
        missing_objects: Vec::new(),
    })
}

struct PublishedPointInfo {
    commit_seq: i64,
    db_data_version: i64,
    sqlite_version: String,
    auth_generation: i64,
    object_count: usize,
    changed_block_count: usize,
    tombstone_count: usize,
    compressed_bytes: i64,
    manifest_sha256: String,
    replication_verified: bool,
    missing_objects: Vec<String>,
}

struct ReferencedBlobRow {
    blake3_hex: String,
    sha256_hex: String,
    size_bytes: i64,
    rel_path: String,
}

struct ReplicaInspection {
    commit_seq: i64,
    db_data_version: i64,
    sqlite_runtime: BackupSqliteRuntimeInfo,
    auth_preservation: BackupAuthPreservationMeta,
    compensation_state: BackupCompensationState,
    table_row_counts: Vec<(String, i64)>,
    referenced_blobs: Vec<ReferencedBlobRow>,
}

fn inspect_consistent_replica(
    replica_path: &Path,
    sidecar_auth_gen: i64,
) -> Result<ReplicaInspection, BackupError> {
    let conn = Connection::open_with_flags(
        replica_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let journal_mode: String = conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap_or_else(|_| "unknown".to_owned());
    let db_data_version: i64 = conn
        .pragma_query_value(None, "data_version", |r| r.get(0))
        .unwrap_or(1);

    let mut opt_stmt = conn.prepare("PRAGMA compile_options")?;
    let opts: Vec<String> = opt_stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let has_fts5 = opts.iter().any(|o| o.eq_ignore_ascii_case("ENABLE_FTS5"));

    let sqlite_runtime = BackupSqliteRuntimeInfo {
        sqlite_version: rusqlite::version().to_owned(),
        journal_mode: journal_mode.to_ascii_lowercase(),
        has_fts5,
        online_backup_api_used: true,
        compile_options_count: opts.len(),
    };

    let biz_seq: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(id), 0) FROM business_events",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let audit_max: i64 = conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM audit_logs", [], |r| {
            r.get(0)
        })
        .unwrap_or(0);
    let audit_cnt: i64 = conn
        .query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))
        .unwrap_or(0);
    let rev_cnt: i64 = conn
        .query_row("SELECT COUNT(*) FROM revocation_log", [], |r| r.get(0))
        .unwrap_or(0);
    let rev_max: i64 = conn
        .query_row("SELECT COALESCE(MAX(id), 0) FROM revocation_log", [], |r| {
            r.get(0)
        })
        .unwrap_or(0);
    let db_auth_gen: i64 = conn
        .query_row(
            "SELECT auth_generation FROM auth_state WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(1);

    let auth_preservation = BackupAuthPreservationMeta {
        auth_generation: db_auth_gen.max(sidecar_auth_gen),
        revocation_log_count: rev_cnt,
        revocation_log_max_id: rev_max,
        audit_logs_count: audit_cnt,
        audit_logs_max_id: audit_max,
        preserved_outside_business_rollback: true,
    };

    let pending_jobs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM job_queue WHERE status IN ('pending', 'waiting')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let running_jobs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM job_queue WHERE status = 'running'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let failed_jobs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM job_queue WHERE status = 'failed'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let pending_webhooks: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM webhook_deliveries WHERE status IN ('pending', 'retrying')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let pending_uploads: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM file_upload_sessions WHERE status = 'open'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let compensation_state = BackupCompensationState {
        pending_jobs,
        running_jobs,
        failed_jobs,
        pending_webhook_deliveries: pending_webhooks,
        pending_upload_sessions: pending_uploads,
    };

    let mut table_row_counts = Vec::new();
    for tbl in [
        "users",
        "projects",
        "tasks",
        "doc_documents",
        "tbl_tables",
        "tbl_records",
        "files",
        "file_versions",
        "file_blobs",
    ] {
        let cnt: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {tbl}"), [], |r| r.get(0))
            .unwrap_or(0);
        table_row_counts.push((tbl.to_owned(), cnt));
    }

    // Collect every blob actively referenced by non-deleted files at this replica commit boundary!
    let mut stmt = conn.prepare(
        "SELECT DISTINCT fb.blake3_hex, fb.sha256_hex, fb.size_bytes, fb.rel_path
         FROM file_blobs fb
         JOIN file_versions fv ON fv.blob_id = fb.id
         JOIN files f ON f.id = fv.file_id
         WHERE f.deleted_at_ms IS NULL
         ORDER BY fb.blake3_hex ASC",
    )?;
    let referenced_blobs = stmt
        .query_map([], |r| {
            Ok(ReferencedBlobRow {
                blake3_hex: r.get(0)?,
                sha256_hex: r.get(1)?,
                size_bytes: r.get(2)?,
                rel_path: r.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(ReplicaInspection {
        commit_seq: biz_seq.max(audit_max),
        db_data_version,
        sqlite_runtime,
        auth_preservation,
        compensation_state,
        table_row_counts,
        referenced_blobs,
    })
}

fn load_point_manifest(
    backup_root: &Path,
    backup_id: &str,
) -> Result<BackupPointManifest, BackupError> {
    let p = backup_root
        .join("points")
        .join(backup_id)
        .join("manifest.json");
    let bytes = fs::read(&p).map_err(|e| {
        BackupError::VerificationFailed(format!("missing manifest for '{backup_id}': {e}"))
    })?;
    serde_json::from_slice(&bytes).map_err(|e| {
        BackupError::VerificationFailed(format!("corrupt manifest for '{backup_id}': {e}"))
    })
}

fn unwrap_point_dek(
    manifest: &BackupPointManifest,
    keyring: &MasterKeyRing,
) -> Result<[u8; 32], BackupError> {
    let master_key = keyring
        .get(manifest.key_version)
        .map_err(|e| BackupError::KeyError(e.to_string()))?;
    let aad = format!(
        "nookrel:backup:dek:{}:v{}",
        manifest.backup_id, manifest.key_version
    );
    let ct = decode_hex(&manifest.encrypted_dek_hex)?;
    let dek_vec = aead_open_bytes(master_key, aad.as_bytes(), &ct)?;
    dek_vec
        .try_into()
        .map_err(|_| BackupError::Crypto("invalid unwrapped DEK length".to_owned()))
}

fn verify_backup_chain_on_disk(
    backup_root: &Path,
    target_backup_id: &str,
    keyring: &MasterKeyRing,
    replication_root: Option<&Path>,
) -> Result<BackupVerifyReportDto, BackupError> {
    let mut errors = Vec::new();
    let mut chain_manifests: Vec<BackupPointManifest> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut cursor = Some(target_backup_id.to_owned());
    let mut target_manifest_sha = String::new();

    // 1. Walk ancestry chain back to full baseline, verifying each manifest.sha256!
    while let Some(bid) = cursor {
        if !visited.insert(bid.clone()) {
            errors.push(format!("cycle detected in backup chain at '{bid}'"));
            break;
        }
        let m_path = backup_root.join("points").join(&bid).join("manifest.json");
        let sha_path = backup_root
            .join("points")
            .join(&bid)
            .join("manifest.sha256");
        let m_bytes = match fs::read(&m_path) {
            Ok(b) => b,
            Err(e) => {
                errors.push(format!("missing ancestor manifest '{bid}': {e}"));
                break;
            }
        };
        let actual_m_sha = sha256_hex(&m_bytes);
        if bid == target_backup_id {
            target_manifest_sha = actual_m_sha.clone();
        }
        match fs::read_to_string(&sha_path) {
            Ok(decl) if decl.trim() == actual_m_sha => {}
            Ok(decl) => errors.push(format!(
                "manifest.sha256 mismatch for '{bid}' (declared {}, actual {actual_m_sha})",
                decl.trim()
            )),
            Err(e) => errors.push(format!("missing manifest.sha256 for '{bid}': {e}")),
        }
        let manifest: BackupPointManifest = match serde_json::from_slice(&m_bytes) {
            Ok(m) => m,
            Err(e) => {
                errors.push(format!("corrupt manifest JSON for '{bid}': {e}"));
                break;
            }
        };
        let next = manifest.parent_id.clone();
        chain_manifests.push(manifest);
        cursor = next;
    }

    let Some(target) = chain_manifests.first().cloned() else {
        return Ok(BackupVerifyReportDto {
            ok: false,
            backup_id: target_backup_id.to_owned(),
            baseline_id: String::new(),
            chain_ids: Vec::new(),
            verified_blocks: 0,
            verified_blobs: 0,
            replication_verified: false,
            manifest_sha256: target_manifest_sha,
            reconstructed_db_sha256: String::new(),
            errors,
        });
    };

    // Ensure chain terminates cleanly at target.baseline_id with kind == "full"!
    if let Some(root) = chain_manifests.last()
        && (root.backup_id != target.baseline_id || root.kind != "full")
    {
        errors.push(format!(
            "broken baseline: chain terminates at '{}' (kind={}), expected full baseline '{}'",
            root.backup_id, root.kind, target.baseline_id
        ));
    }

    let chain_ids: Vec<String> = chain_manifests
        .iter()
        .rev()
        .map(|m| m.backup_id.clone())
        .collect();

    // Unwrap DEKs for all points in the chain
    let mut deks: BTreeMap<String, [u8; 32]> = BTreeMap::new();
    for m in &chain_manifests {
        match unwrap_point_dek(m, keyring) {
            Ok(dek) => {
                deks.insert(m.backup_id.clone(), dek);
            }
            Err(e) => errors.push(format!("unwrap DEK failed for '{}': {e}", m.backup_id)),
        }
    }

    // 2. Decrypt, decompress, and verify EVERY DB block & full DB replica SHA-256!
    let mut db_hasher = Sha256::new();
    let mut verified_blocks = 0usize;
    for blk in &target.db_blocks {
        let p = backup_root.join(&blk.enc_rel_path);
        match fs::read(&p) {
            Ok(ct) => {
                let actual_enc_sha = sha256_hex(&ct);
                if actual_enc_sha != blk.enc_sha256 {
                    errors.push(format!(
                        "block {} ciphertext sha256 mismatch (expected {}, got {actual_enc_sha})",
                        blk.block_index, blk.enc_sha256
                    ));
                    continue;
                }
                let Some(dek) = deks.get(&blk.stored_in_backup_id) else {
                    errors.push(format!(
                        "missing DEK for block {} owner '{}'",
                        blk.block_index, blk.stored_in_backup_id
                    ));
                    continue;
                };
                let aad = format!(
                    "nookrel:backup:obj:{}:blk:{}",
                    blk.stored_in_backup_id, blk.block_index
                );
                match aead_open_bytes(dek, aad.as_bytes(), &ct)
                    .and_then(|z| zstd_decompress_bounded(&z, blk.plain_size_bytes + 4096))
                {
                    Ok(plain) => {
                        let psha = sha256_hex(&plain);
                        if psha != blk.plain_sha256 {
                            errors.push(format!(
                                "block {} plaintext sha256 mismatch",
                                blk.block_index
                            ));
                        } else {
                            db_hasher.update(&plain);
                            verified_blocks += 1;
                        }
                    }
                    Err(e) => errors.push(format!(
                        "block {} decrypt/zstd failed: {e}",
                        blk.block_index
                    )),
                }
            }
            Err(e) => errors.push(format!(
                "missing block {} ({}): {e}",
                blk.block_index, blk.enc_rel_path
            )),
        }
    }
    let reconstructed_db_sha256 = hex_lower(&db_hasher.finalize());
    if verified_blocks == target.db_blocks.len()
        && reconstructed_db_sha256 != target.db_replica_sha256
    {
        errors.push(format!(
            "reconstructed DB sha256 mismatch (declared {}, computed {reconstructed_db_sha256})",
            target.db_replica_sha256
        ));
    }

    // 3. Stream-decrypt, decompress, and verify EVERY referenced immutable file blob with O(1) RAM!
    //    Supports arbitrarily large (>128 MiB / 1 GiB+) streaming blobs AND legacy v1 blobs!
    let mut verified_blobs = 0usize;
    for blob in &target.file_blobs {
        let p = backup_root.join(&blob.enc_rel_path);
        if !p.is_file() {
            errors.push(format!(
                "missing blob {} ({})",
                blob.blake3_hex, blob.enc_rel_path
            ));
            continue;
        }
        let Some(dek) = deks.get(&blob.stored_in_backup_id) else {
            errors.push(format!(
                "missing DEK for blob {} owner '{}'",
                blob.blake3_hex, blob.stored_in_backup_id
            ));
            continue;
        };
        let aad = format!(
            "nookrel:backup:obj:{}:blob:{}",
            blob.stored_in_backup_id, blob.blake3_hex
        );
        let declared_size = blob.size_bytes.max(0) as u64;
        match verify_or_decrypt_blob_file(
            &p,
            Some(&blob.enc_sha256),
            &blob.sha256_hex,
            declared_size,
            dek,
            aad.as_bytes(),
            None,
        ) {
            Ok(_) => verified_blobs += 1,
            Err(e) => errors.push(format!("blob {} decrypt/zstd failed: {e}", blob.blake3_hex)),
        }
    }

    // 4. If replication target configured, stream-verify replicated copy checksums (O(1) RAM)!
    let mut replication_verified = false;
    if let Some(rep_root) = replication_root {
        let mut rep_ok = true;
        for cid in &chain_ids {
            let local_m = backup_root.join("points").join(cid).join("manifest.json");
            let rep_m = rep_root.join("points").join(cid).join("manifest.json");
            match (
                sha256_file_streaming(&local_m),
                sha256_file_streaming(&rep_m),
            ) {
                (Ok((a, _)), Ok((b, _))) if a == b => {}
                _ => {
                    rep_ok = false;
                    errors.push(format!(
                        "replicated manifest missing or mismatched for '{cid}'"
                    ));
                }
            }
        }
        for blk in &target.db_blocks {
            let rep_p = rep_root.join(&blk.enc_rel_path);
            match sha256_file_streaming(&rep_p) {
                Ok((sha, _)) if sha == blk.enc_sha256 => {}
                _ => {
                    rep_ok = false;
                    errors.push(format!(
                        "replicated block {} missing or sha256 mismatch",
                        blk.block_index
                    ));
                }
            }
        }
        for blob in &target.file_blobs {
            let rep_p = rep_root.join(&blob.enc_rel_path);
            match sha256_file_streaming(&rep_p) {
                Ok((sha, _)) if sha == blob.enc_sha256 => {}
                _ => {
                    rep_ok = false;
                    errors.push(format!(
                        "replicated blob {} missing or sha256 mismatch",
                        blob.blake3_hex
                    ));
                }
            }
        }
        replication_verified = rep_ok;
    }

    Ok(BackupVerifyReportDto {
        ok: errors.is_empty(),
        backup_id: target.backup_id,
        baseline_id: target.baseline_id,
        chain_ids,
        verified_blocks,
        verified_blobs,
        replication_verified,
        manifest_sha256: target_manifest_sha,
        reconstructed_db_sha256,
        errors,
    })
}

struct ReconstructedPoint {
    manifest: BackupPointManifest,
    db_bytes: Vec<u8>,
    blobs: Vec<(BackupBlobEntry, Vec<u8>)>,
}

fn reconstruct_point_from_disk(
    backup_root: &Path,
    target_backup_id: &str,
    keyring: &MasterKeyRing,
) -> Result<ReconstructedPoint, BackupError> {
    let report = verify_backup_chain_on_disk(backup_root, target_backup_id, keyring, None)?;
    if !report.ok {
        return Err(BackupError::VerificationFailed(report.errors.join("; ")));
    }
    let target = load_point_manifest(backup_root, target_backup_id)?;
    let mut deks: HashMap<String, [u8; 32]> = HashMap::new();
    for cid in &report.chain_ids {
        let m = load_point_manifest(backup_root, cid)?;
        deks.insert(cid.clone(), unwrap_point_dek(&m, keyring)?);
    }

    let mut db_bytes = Vec::with_capacity(target.db_total_bytes as usize);
    for blk in &target.db_blocks {
        let ct = fs::read(backup_root.join(&blk.enc_rel_path))?;
        let dek = deks
            .get(&blk.stored_in_backup_id)
            .ok_or_else(|| BackupError::KeyError("missing DEK during reconstruct".to_owned()))?;
        let aad = format!(
            "nookrel:backup:obj:{}:blk:{}",
            blk.stored_in_backup_id, blk.block_index
        );
        let z = aead_open_bytes(dek, aad.as_bytes(), &ct)?;
        let plain = zstd_decompress_bounded(&z, blk.plain_size_bytes + 4096)?;
        db_bytes.extend_from_slice(&plain);
    }

    let mut blobs_out = Vec::with_capacity(target.file_blobs.len());
    for blob in &target.file_blobs {
        let enc_path = backup_root.join(&blob.enc_rel_path);
        let dek = deks
            .get(&blob.stored_in_backup_id)
            .ok_or_else(|| BackupError::KeyError("missing DEK during reconstruct".to_owned()))?;
        let aad = format!(
            "nookrel:backup:obj:{}:blob:{}",
            blob.stored_in_backup_id, blob.blake3_hex
        );
        let declared_size = blob.size_bytes.max(0) as u64;
        let mut plain = Vec::with_capacity((declared_size as usize).min(16 * 1024 * 1024));
        verify_or_decrypt_blob_file(
            &enc_path,
            Some(&blob.enc_sha256),
            &blob.sha256_hex,
            declared_size,
            dek,
            aad.as_bytes(),
            Some(&mut plain as &mut dyn Write),
        )?;
        blobs_out.push((blob.clone(), plain));
    }

    Ok(ReconstructedPoint {
        manifest: target,
        db_bytes,
        blobs: blobs_out,
    })
}

fn replicate_chain_to_independent_media(
    backup_root: &Path,
    target_root: &Path,
    chain_ids: &[String],
) -> Result<(), BackupError> {
    fs::create_dir_all(target_root).map_err(|e| {
        BackupError::ReplicationFailed(format!("cannot create replication target dir: {e}"))
    })?;
    if let (Ok(c_src), Ok(c_dst)) = (fs::canonicalize(backup_root), fs::canonicalize(target_root))
        && (c_dst == c_src || c_dst.starts_with(&c_src))
    {
        return Err(BackupError::ReplicationFailed(
            "replication target must be independent from local backup_dir".to_owned(),
        ));
    }
    for cid in chain_ids {
        let src_pt = backup_root.join("points").join(cid);
        let dst_pt = target_root.join("points").join(cid);
        copy_dir_atomic_verified(&src_pt, &dst_pt)?;
    }
    Ok(())
}

fn copy_dir_atomic_verified(src: &Path, dst: &Path) -> Result<(), BackupError> {
    fs::create_dir_all(dst).map_err(|e| {
        BackupError::ReplicationFailed(format!("replication mkdir failed ({}): {e}", dst.display()))
    })?;
    for entry in fs::read_dir(src)
        .map_err(|e| BackupError::ReplicationFailed(format!("replication read_dir failed: {e}")))?
    {
        let entry = entry.map_err(|e| BackupError::ReplicationFailed(e.to_string()))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = entry
            .metadata()
            .map_err(|e| BackupError::ReplicationFailed(e.to_string()))?;
        if meta.is_dir() {
            copy_dir_atomic_verified(&src_path, &dst_path)?;
        } else if meta.is_file() {
            copy_file_atomic_verified_streaming(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

fn map_point_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BackupRecoveryPointDto> {
    let miss_raw: String = r.get(18)?;
    let started: i64 = r.get(22)?;
    let finished: Option<i64> = r.get(23)?;
    Ok(BackupRecoveryPointDto {
        backup_id: r.get(0)?,
        kind: r.get(1)?,
        status: r.get(2)?,
        baseline_id: r.get(3)?,
        parent_id: r.get(4)?,
        format_version: r.get(5)?,
        key_version: r.get(6)?,
        commit_seq: r.get(7)?,
        db_data_version: r.get(8)?,
        sqlite_version: r.get(9)?,
        auth_generation: r.get(10)?,
        object_count: r.get::<_, i64>(11)?.max(0) as usize,
        changed_block_count: r.get::<_, i64>(12)?.max(0) as usize,
        tombstone_count: r.get::<_, i64>(13)?.max(0) as usize,
        compressed_bytes: r.get(14)?,
        manifest_sha256: r.get(15)?,
        replication_target: r.get(16)?,
        replication_verified: r.get::<_, i64>(17)? != 0,
        missing_objects: serde_json::from_str(&miss_raw).unwrap_or_default(),
        error_message: r.get(19)?,
        local_path: r.get(20)?,
        created_by_uid: r.get(21)?,
        started_at_ms: started,
        finished_at_ms: finished,
        expires_at_ms: r.get(24)?,
        elapsed_ms: finished.map(|f| (f - started).max(0)).unwrap_or(0),
    })
}
