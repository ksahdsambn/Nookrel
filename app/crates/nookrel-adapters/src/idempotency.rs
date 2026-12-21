//! SQLite-backed idempotency store, cursor pagination, and optimistic version-conflict checks (T010).

use crate::db::DbError;
use nookrel_contracts::api::{
    CursorPage, ErrorCode, validate_idempotency_key, validate_page_limit,
};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvItem {
    pub id: i64,
    pub key: String,
    pub val: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotentOutcome {
    Executed(String),
    Replayed(String),
    Conflict,
    InvalidKey,
}

/// Ensure the idempotency_keys table exists (also included in MIGRATIONS V003).
pub fn execute_idempotent<F>(
    conn: &mut Connection,
    scope: &str,
    key: &str,
    request_hash: &str,
    now_epoch_s: i64,
    ttl_s: i64,
    action: F,
) -> Result<IdempotentOutcome, DbError>
where
    F: FnOnce(&rusqlite::Transaction<'_>) -> Result<String, DbError>,
{
    if validate_idempotency_key(key).is_err() {
        return Ok(IdempotentOutcome::InvalidKey);
    }
    let tx = conn.transaction()?;

    // Clean expired entry for this (scope, key) if present.
    tx.execute(
        "DELETE FROM idempotency_keys WHERE scope = ?1 AND idem_key = ?2 AND expires_at <= ?3",
        params![scope, key, now_epoch_s],
    )?;

    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT request_hash, response_json FROM idempotency_keys WHERE scope = ?1 AND idem_key = ?2",
            params![scope, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    if let Some((stored_hash, response_json)) = existing {
        tx.commit()?;
        if stored_hash == request_hash {
            return Ok(IdempotentOutcome::Replayed(response_json));
        }
        return Ok(IdempotentOutcome::Conflict);
    }

    let response_json = action(&tx)?;
    tx.execute(
        "INSERT INTO idempotency_keys (scope, idem_key, request_hash, response_json, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![scope, key, request_hash, response_json, now_epoch_s + ttl_s],
    )?;
    tx.commit()?;
    Ok(IdempotentOutcome::Executed(response_json))
}

/// Update a `kv_records` row only if `version == expected_version`; otherwise return current version.
pub fn update_kv_checked(
    conn: &mut Connection,
    record_key: &str,
    new_val: &str,
    expected_version: i64,
) -> Result<Result<i64, (ErrorCode, Option<i64>)>, DbError> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let current: Option<i64> = tx
        .query_row(
            "SELECT version FROM kv_records WHERE record_key = ?1",
            [record_key],
            |r| r.get(0),
        )
        .optional()?;
    match current {
        None => {
            tx.commit()?;
            Ok(Err((ErrorCode::NotFound, None)))
        }
        Some(v) if v != expected_version => {
            tx.commit()?;
            Ok(Err((ErrorCode::VersionConflict, Some(v))))
        }
        Some(v) => {
            let next_v = v + 1;
            let updated = tx.execute(
                "UPDATE kv_records SET record_val = ?1, version = ?2 WHERE record_key = ?3 AND version = ?4",
                params![new_val, next_v, record_key, expected_version],
            )?;
            if updated != 1 {
                let latest: Option<i64> = tx
                    .query_row(
                        "SELECT version FROM kv_records WHERE record_key = ?1",
                        [record_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                tx.commit()?;
                return Ok(Err((ErrorCode::VersionConflict, latest)));
            }
            tx.commit()?;
            Ok(Ok(next_v))
        }
    }
}

/// Stable cursor pagination over `kv_records` ordered by `id ASC` (zero skips, zero duplicates).
pub fn list_kv_cursor_page(
    conn: &Connection,
    after_id: Option<i64>,
    limit: usize,
) -> Result<Result<CursorPage<KvItem>, ErrorCode>, DbError> {
    let limit = match validate_page_limit(limit) {
        Ok(n) => n,
        Err(e) => return Ok(Err(e)),
    };
    let cursor = after_id.unwrap_or(0);
    let fetch = (limit + 1) as i64;
    let mut stmt = conn.prepare(
        "SELECT id, record_key, record_val, version FROM kv_records WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
    )?;
    let mut rows: Vec<KvItem> = stmt
        .query_map(params![cursor, fetch], |r| {
            Ok(KvItem {
                id: r.get(0)?,
                key: r.get(1)?,
                val: r.get(2)?,
                version: r.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    let next_cursor = if has_more {
        rows.last().map(|r| r.id)
    } else {
        None
    };

    Ok(Ok(CursorPage {
        items: rows,
        next_cursor,
        has_more,
    }))
}
