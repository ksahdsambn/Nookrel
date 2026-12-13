//! SQLite WAL database engine with dedicated single-writer thread, bounded reader threads,
//! PRD 13.4 PRAGMAs, versioned migrations, FTS5, batching, checkpoints, and online backup (T009).

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("db worker closed")]
    WorkerClosed,
    #[error("migration failed at version {version}: {reason}")]
    Migration { version: u32, reason: String },
    #[error("invalid database configuration: {0}")]
    InvalidConfig(String),
}

/// Verified PRAGMA snapshot for a live SQLite connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PragmaState {
    pub sqlite_version: String,
    pub journal_mode: String,
    pub synchronous: i64,
    pub foreign_keys: i64,
    pub cache_size: i64,
    pub temp_store: i64,
    pub busy_timeout: i64,
    pub has_fts5: bool,
}

/// WAL checkpoint summary returned by `PRAGMA wal_checkpoint(TRUNCATE)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointResult {
    pub busy: i64,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// All built-in versioned migrations (append-only, backward-compatible).
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "001_initial_core",
        sql: "
            CREATE TABLE IF NOT EXISTS instances (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                instance_uid TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS kv_records (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                instance_id INTEGER NOT NULL REFERENCES instances(id) ON DELETE RESTRICT,
                record_key TEXT NOT NULL UNIQUE,
                record_val TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                updated_at TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS fts_items USING fts5(
                title,
                body
            );
        ",
    },
    Migration {
        version: 2,
        name: "002_compatible_note_column",
        sql: "
            ALTER TABLE kv_records ADD COLUMN note TEXT NOT NULL DEFAULT '';
        ",
    },
    Migration {
        version: 3,
        name: "003_idempotency_keys",
        sql: "
            CREATE TABLE IF NOT EXISTS idempotency_keys (
                scope TEXT NOT NULL,
                idem_key TEXT NOT NULL,
                request_hash TEXT NOT NULL,
                response_json TEXT NOT NULL,
                expires_at INTEGER NOT NULL,
                PRIMARY KEY (scope, idem_key)
            );
        ",
    },
    Migration {
        version: 4,
        name: "004_events_outbox_audit",
        sql: "
            CREATE TABLE IF NOT EXISTS business_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                event_uid TEXT NOT NULL UNIQUE,
                request_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,
                action TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                resource_id TEXT NOT NULL,
                resource_version INTEGER NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS outbox_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                event_uid TEXT NOT NULL UNIQUE,
                topic TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                request_id TEXT NOT NULL,
                actor_id TEXT NOT NULL,
                action TEXT NOT NULL,
                outcome TEXT NOT NULL,
                detail TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS trg_audit_no_update
            BEFORE UPDATE ON audit_logs
            BEGIN
                SELECT RAISE(ABORT, 'audit_logs is append-only');
            END;
            CREATE TRIGGER IF NOT EXISTS trg_audit_no_delete
            BEFORE DELETE ON audit_logs
            BEGIN
                SELECT RAISE(ABORT, 'audit_logs is append-only');
            END;
        ",
    },
    Migration {
        version: 5,
        name: "005_job_queue_and_outbox_delivery",
        sql: "
            CREATE TABLE IF NOT EXISTS job_queue (
                job_id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                priority INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'pending',
                idempotency_key TEXT UNIQUE,
                payload_json TEXT NOT NULL,
                checkpoint_json TEXT,
                attempts INTEGER NOT NULL DEFAULT 0,
                max_attempts INTEGER NOT NULL DEFAULT 3,
                run_after_ms INTEGER NOT NULL,
                lease_owner TEXT,
                lease_token TEXT,
                lease_expires_at_ms INTEGER,
                last_error TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_job_queue_sched
                ON job_queue(status, run_after_ms, priority DESC, created_at_ms ASC);
            CREATE INDEX IF NOT EXISTS idx_job_queue_lease
                ON job_queue(status, lease_expires_at_ms);
            CREATE TABLE IF NOT EXISTS outbox_deliveries (
                event_uid TEXT PRIMARY KEY,
                delivered_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 6,
        name: "006_users_identity",
        sql: "
            CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_uid TEXT NOT NULL UNIQUE,
                username_raw TEXT NOT NULL,
                username_norm TEXT NOT NULL UNIQUE,
                email_raw TEXT,
                email_norm TEXT UNIQUE,
                email_verified INTEGER NOT NULL DEFAULT 0,
                password_hash TEXT NOT NULL,
                locale TEXT NOT NULL DEFAULT 'zh-CN',
                account_kind TEXT NOT NULL DEFAULT 'human',
                status TEXT NOT NULL DEFAULT 'active',
                must_change_password INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 7,
        name: "007_root_team_and_memberships",
        sql: "
            CREATE TABLE IF NOT EXISTS root_team (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                team_uid TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                initialized_at TEXT NOT NULL,
                init_token_hash TEXT NOT NULL,
                recovery_code_hash TEXT NOT NULL,
                recovery_used INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS team_memberships (
                user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE RESTRICT,
                team_id INTEGER NOT NULL REFERENCES root_team(id) ON DELETE RESTRICT,
                role TEXT NOT NULL,
                can_create_project INTEGER NOT NULL DEFAULT 0,
                joined_at TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 8,
        name: "008_server_sessions",
        sql: "
            CREATE TABLE IF NOT EXISTS sessions (
                session_uid TEXT PRIMARY KEY,
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
                token_hash TEXT NOT NULL UNIQUE,
                csrf_token TEXT NOT NULL,
                device_label TEXT NOT NULL,
                source_ip TEXT NOT NULL,
                auth_generation INTEGER NOT NULL DEFAULT 1,
                last_reauth_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                revoked_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id, revoked_at_ms);
        ",
    },
    Migration {
        version: 9,
        name: "009_team_invitations",
        sql: "
            CREATE TABLE IF NOT EXISTS team_invitations (
                invite_uid TEXT PRIMARY KEY,
                token_hash TEXT NOT NULL UNIQUE,
                created_by_user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
                target_username_norm TEXT,
                target_email_norm TEXT,
                team_role TEXT NOT NULL DEFAULT 'member',
                expires_at_ms INTEGER NOT NULL,
                revoked_at_ms INTEGER,
                accepted_at_ms INTEGER,
                accepted_user_id INTEGER REFERENCES users(id) ON DELETE RESTRICT,
                created_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 10,
        name: "010_auth_action_tokens",
        sql: "
            CREATE TABLE IF NOT EXISTS auth_action_tokens (
                token_uid TEXT PRIMARY KEY,
                purpose TEXT NOT NULL,
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
                target_email_norm TEXT,
                token_hash TEXT NOT NULL UNIQUE,
                expires_at_ms INTEGER NOT NULL,
                used_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_auth_action_tokens_user
                ON auth_action_tokens(user_id, purpose, used_at_ms);
        ",
    },
    Migration {
        version: 11,
        name: "011_auth_generation_and_revocation_log",
        sql: "
            CREATE TABLE IF NOT EXISTS auth_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                auth_generation INTEGER NOT NULL DEFAULT 1,
                updated_at_ms INTEGER NOT NULL
            );
            INSERT OR IGNORE INTO auth_state (id, auth_generation, updated_at_ms)
            VALUES (1, 1, 0);
            CREATE TABLE IF NOT EXISTS revocation_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                subject_type TEXT NOT NULL,
                subject_id TEXT NOT NULL,
                reason TEXT NOT NULL,
                auth_generation INTEGER NOT NULL,
                actor_id TEXT NOT NULL,
                revoked_at_ms INTEGER NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS trg_revocation_no_update
            BEFORE UPDATE ON revocation_log
            BEGIN
                SELECT RAISE(ABORT, 'revocation_log is append-only');
            END;
            CREATE TRIGGER IF NOT EXISTS trg_revocation_no_delete
            BEFORE DELETE ON revocation_log
            BEGIN
                SELECT RAISE(ABORT, 'revocation_log is append-only');
            END;
        ",
    },
    Migration {
        version: 12,
        name: "012_projects_and_memberships",
        sql: "
            CREATE TABLE IF NOT EXISTS projects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_uid TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                visibility TEXT NOT NULL DEFAULT 'private',
                status TEXT NOT NULL DEFAULT 'active',
                created_by_user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS project_memberships (
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE RESTRICT,
                subject_uid TEXT NOT NULL,
                subject_kind TEXT NOT NULL DEFAULT 'human',
                role TEXT NOT NULL,
                explicit_deny_actions TEXT NOT NULL DEFAULT '',
                allow_export INTEGER NOT NULL DEFAULT 0,
                allow_delete_own INTEGER NOT NULL DEFAULT 0,
                allow_shared_layout INTEGER NOT NULL DEFAULT 0,
                granted_actions TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (project_id, subject_uid)
            );
        ",
    },
    Migration {
        version: 13,
        name: "013_agents_identity",
        sql: "
            CREATE TABLE IF NOT EXISTS agents (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                agent_uid TEXT NOT NULL UNIQUE,
                display_name TEXT NOT NULL,
                responsibility TEXT NOT NULL,
                owner_user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
                status TEXT NOT NULL DEFAULT 'active',
                web_login_enabled INTEGER NOT NULL DEFAULT 0,
                rest_enabled INTEGER NOT NULL DEFAULT 0,
                mcp_enabled INTEGER NOT NULL DEFAULT 0,
                web_user_id INTEGER UNIQUE REFERENCES users(id) ON DELETE RESTRICT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 14,
        name: "014_agent_tokens_and_provider_secrets",
        sql: "
            CREATE TABLE IF NOT EXISTS agent_tokens (
                token_uid TEXT PRIMARY KEY,
                agent_id INTEGER NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
                channel TEXT NOT NULL,
                project_uid TEXT,
                token_fingerprint TEXT NOT NULL,
                token_hash TEXT NOT NULL UNIQUE,
                expires_at_ms INTEGER NOT NULL,
                revoked_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_agent_tokens_agent ON agent_tokens(agent_id, channel);
            CREATE TABLE IF NOT EXISTS provider_secrets (
                secret_uid TEXT PRIMARY KEY,
                provider_name TEXT NOT NULL,
                key_version INTEGER NOT NULL,
                wrapped_dek_hex TEXT NOT NULL,
                ciphertext_hex TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 15,
        name: "015_edit_leases_and_synthetic_resources",
        sql: "
            CREATE TABLE IF NOT EXISTS edit_leases (
                resource_key TEXT PRIMARY KEY,
                holder_uid TEXT NOT NULL,
                holder_kind TEXT NOT NULL,
                lease_token TEXT NOT NULL UNIQUE,
                expires_at_ms INTEGER NOT NULL,
                acquired_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS synthetic_resources (
                resource_key TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                content TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                updated_by TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 16,
        name: "016_immutable_versions_and_batches",
        sql: "
            CREATE TABLE IF NOT EXISTS resource_versions (
                version_id INTEGER PRIMARY KEY AUTOINCREMENT,
                resource_key TEXT NOT NULL,
                version_num INTEGER NOT NULL,
                content TEXT NOT NULL,
                author_uid TEXT NOT NULL,
                batch_uid TEXT,
                snapshot_name TEXT,
                is_restore INTEGER NOT NULL DEFAULT 0,
                created_at_ms INTEGER NOT NULL,
                UNIQUE(resource_key, version_num)
            );
            CREATE TRIGGER IF NOT EXISTS trg_versions_no_update
            BEFORE UPDATE ON resource_versions
            BEGIN
                SELECT RAISE(ABORT, 'resource_versions is immutable');
            END;
            CREATE TRIGGER IF NOT EXISTS trg_versions_no_delete
            BEFORE DELETE ON resource_versions
            BEGIN
                SELECT RAISE(ABORT, 'resource_versions is immutable');
            END;
            CREATE TABLE IF NOT EXISTS batch_changes (
                batch_uid TEXT NOT NULL,
                resource_key TEXT NOT NULL,
                before_version_num INTEGER NOT NULL,
                before_content TEXT NOT NULL,
                after_version_num INTEGER NOT NULL,
                after_content TEXT NOT NULL,
                PRIMARY KEY (batch_uid, resource_key)
            );
        ",
    },
    Migration {
        version: 17,
        name: "017_recycle_bin_and_references",
        sql: "
            CREATE TABLE IF NOT EXISTS recycle_bin (
                trash_uid TEXT PRIMARY KEY,
                resource_key TEXT NOT NULL UNIQUE,
                original_location TEXT NOT NULL,
                title TEXT NOT NULL,
                content TEXT NOT NULL,
                version INTEGER NOT NULL,
                deleted_by TEXT NOT NULL,
                deleted_at_ms INTEGER NOT NULL,
                expires_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS resource_references (
                source_key TEXT NOT NULL,
                target_key TEXT NOT NULL,
                ref_kind TEXT NOT NULL,
                PRIMARY KEY (source_key, target_key, ref_kind)
            );
        ",
    },
];

/// Apply PRD 13.4 PRAGMAs to a writer or reader connection.
pub fn configure_connection(conn: &Connection, read_only: bool) -> Result<(), DbError> {
    conn.busy_timeout(Duration::from_millis(5000))?;
    if !read_only {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
    } else {
        conn.pragma_update(None, "query_only", "ON")?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "cache_size", -2048)?;
    conn.pragma_update(None, "temp_store", "FILE")?;
    Ok(())
}

/// Inspect active PRAGMAs and compile options.
pub fn inspect_pragmas(conn: &Connection) -> Result<PragmaState, DbError> {
    let journal_mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
    let synchronous: i64 = conn.pragma_query_value(None, "synchronous", |r| r.get(0))?;
    let foreign_keys: i64 = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
    let cache_size: i64 = conn.pragma_query_value(None, "cache_size", |r| r.get(0))?;
    let temp_store: i64 = conn.pragma_query_value(None, "temp_store", |r| r.get(0))?;
    let busy_timeout: i64 = conn.pragma_query_value(None, "busy_timeout", |r| r.get(0))?;

    let mut stmt = conn.prepare("PRAGMA compile_options")?;
    let opts: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let has_fts5 = opts.iter().any(|o| o.eq_ignore_ascii_case("ENABLE_FTS5"));

    Ok(PragmaState {
        sqlite_version: rusqlite::version().to_owned(),
        journal_mode: journal_mode.to_ascii_lowercase(),
        synchronous,
        foreign_keys,
        cache_size,
        temp_store,
        busy_timeout,
        has_fts5,
    })
}

/// Apply all pending migrations up to `max_version` (or all if `None`) atomically per version.
pub fn run_migrations(
    conn: &mut Connection,
    migrations: &[Migration],
    max_version: Option<u32>,
) -> Result<usize, DbError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;

    let mut applied_count = 0usize;
    for m in migrations {
        if let Some(cap) = max_version
            && m.version > cap
        {
            continue;
        }
        let exists: i64 = conn.query_row(
            "SELECT COUNT(1) FROM schema_migrations WHERE version = ?1",
            [m.version],
            |r| r.get(0),
        )?;
        if exists > 0 {
            continue;
        }

        let tx = conn.transaction()?;
        if let Err(e) = tx.execute_batch(m.sql) {
            let _ = tx.rollback();
            return Err(DbError::Migration {
                version: m.version,
                reason: e.to_string(),
            });
        }
        let now = OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned());
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![m.version, m.name, now],
        )?;
        tx.commit()?;
        applied_count += 1;
    }
    Ok(applied_count)
}

/// Extract normalized DDL schema signature (`sqlite_master`) for structural equivalence tests.
pub fn schema_signature(conn: &Connection) -> Result<Vec<(String, String, String)>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT type, name, COALESCE(sql, '') FROM sqlite_master
         WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE 'fts_items_%'
         ORDER BY type, name",
    )?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

type DbTask = Box<dyn FnOnce(&mut Connection) + Send + 'static>;

/// Dedicated single-writer thread + bounded reader pool (PRD 13.3 & 13.4).
pub struct DbPool {
    db_path: PathBuf,
    writer_tx: Option<mpsc::Sender<DbTask>>,
    reader_tx: Option<mpsc::Sender<DbTask>>,
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl Drop for DbPool {
    fn drop(&mut self) {
        self.writer_tx.take();
        self.reader_tx.take();
        if let Ok(mut guard) = self.handles.lock() {
            for h in guard.drain(..) {
                let _ = h.join();
            }
        }
    }
}

impl DbPool {
    /// Open SQLite database, configure PRD 13.4 PRAGMAs, run migrations to completion,
    /// and spawn 1 writer thread + `read_threads` (1..=2) reader threads.
    pub fn open(
        db_path: &Path,
        read_threads: usize,
        queue_bound: usize,
    ) -> Result<Arc<Self>, DbError> {
        if read_threads == 0 || read_threads > 2 {
            return Err(DbError::InvalidConfig(
                "read_threads must be in 1..=2".to_owned(),
            ));
        }
        if queue_bound == 0 {
            return Err(DbError::InvalidConfig("queue_bound must be > 0".to_owned()));
        }

        // Open and migrate synchronously before declaring pool ready.
        let mut writer_conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure_connection(&writer_conn, false)?;
        run_migrations(&mut writer_conn, MIGRATIONS, None)?;

        let (writer_tx, mut writer_rx) = mpsc::channel::<DbTask>(queue_bound);
        let (reader_tx, reader_rx) = mpsc::channel::<DbTask>(queue_bound);
        let shared_reader_rx = Arc::new(Mutex::new(reader_rx));
        let mut handles = Vec::with_capacity(1 + read_threads);

        let w_handle = thread::Builder::new()
            .name("nookrel-db-writer".to_owned())
            .spawn(move || {
                while let Some(task) = writer_rx.blocking_recv() {
                    task(&mut writer_conn);
                }
            })
            .map_err(|e| DbError::InvalidConfig(format!("spawn writer thread failed: {e}")))?;
        handles.push(w_handle);

        for idx in 0..read_threads {
            let mut r_conn = Connection::open_with_flags(
                db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure_connection(&r_conn, true)?;
            let rx = shared_reader_rx.clone();
            let r_handle = thread::Builder::new()
                .name(format!("nookrel-db-reader-{idx}"))
                .spawn(move || {
                    loop {
                        let next_task = {
                            let mut guard = match rx.lock() {
                                Ok(g) => g,
                                Err(_) => break,
                            };
                            guard.blocking_recv()
                        };
                        match next_task {
                            Some(task) => task(&mut r_conn),
                            None => break,
                        }
                    }
                })
                .map_err(|e| DbError::InvalidConfig(format!("spawn reader thread failed: {e}")))?;
            handles.push(r_handle);
        }

        Ok(Arc::new(Self {
            db_path: db_path.to_path_buf(),
            writer_tx: Some(writer_tx),
            reader_tx: Some(reader_tx),
            handles: Mutex::new(handles),
        }))
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    pub fn is_healthy(&self) -> bool {
        self.writer_tx.as_ref().is_some_and(|tx| !tx.is_closed())
            && self.reader_tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    /// Execute a write closure on the dedicated writer thread without blocking the async runtime.
    pub async fn write<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DbError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: DbTask = Box::new(move |conn| {
            let _ = tx.send(f(conn));
        });
        let sender = self.writer_tx.as_ref().ok_or(DbError::WorkerClosed)?;
        sender.send(job).await.map_err(|_| DbError::WorkerClosed)?;
        rx.await.map_err(|_| DbError::WorkerClosed)?
    }

    /// Execute a read-only closure on a bounded reader thread without blocking the async runtime.
    pub async fn read<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, DbError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: DbTask = Box::new(move |conn| {
            let _ = tx.send(f(conn));
        });
        let sender = self.reader_tx.as_ref().ok_or(DbError::WorkerClosed)?;
        sender.send(job).await.map_err(|_| DbError::WorkerClosed)?;
        rx.await.map_err(|_| DbError::WorkerClosed)?
    }

    /// Split a large list of items into bounded transaction batches so write locks stay short.
    pub async fn write_in_batches<I, F>(
        &self,
        items: Vec<I>,
        batch_size: usize,
        f: F,
    ) -> Result<usize, DbError>
    where
        I: Send + 'static,
        F: Fn(&rusqlite::Transaction<'_>, &I) -> Result<(), DbError> + Send + Sync + 'static,
    {
        if batch_size == 0 {
            return Err(DbError::InvalidConfig("batch_size must be > 0".to_owned()));
        }
        let f = Arc::new(f);
        let mut total = 0usize;
        let mut iter = items.into_iter();
        loop {
            let chunk: Vec<I> = iter.by_ref().take(batch_size).collect();
            if chunk.is_empty() {
                break;
            }
            let f_clone = f.clone();
            let n = self
                .write(move |conn| {
                    let tx = conn.transaction()?;
                    for item in &chunk {
                        f_clone(&tx, item)?;
                    }
                    tx.commit()?;
                    Ok(chunk.len())
                })
                .await?;
            total += n;
        }
        Ok(total)
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` on the writer connection.
    pub async fn checkpoint_truncate(&self) -> Result<CheckpointResult, DbError> {
        self.write(|conn| {
            let (busy, log_frames, checkpointed_frames) =
                conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
            Ok(CheckpointResult {
                busy,
                log_frames,
                checkpointed_frames,
            })
        })
        .await
    }

    /// Create a consistent online backup using SQLite's Online Backup API (PRD 13.5).
    pub async fn online_backup_to(&self, dest: PathBuf) -> Result<(), DbError> {
        self.read(move |src| {
            let mut dst = Connection::open(&dest)?;
            let backup = Backup::new(src, &mut dst)?;
            backup.run_to_completion(64, Duration::from_millis(5), None)?;
            Ok(())
        })
        .await
    }
}
