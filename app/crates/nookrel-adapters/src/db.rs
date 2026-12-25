//! SQLite WAL database engine with dedicated single-writer thread, bounded reader threads,
//! PRD 13.4 PRAGMAs, versioned migrations, FTS5, batching, checkpoints, and online backup (T009).

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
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

/// Summary returned by `DbPool::reclaim_idle_memory_and_wal()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleReclaimReport {
    pub checkpoint: CheckpointResult,
    pub readers_shrunk: usize,
    pub malloc_trimmed: bool,
}

/// Request glibc to return free heap arenas to the OS (`malloc_trim(0)`).
/// Safe no-op returning `false` on non-glibc / non-Linux targets.
pub fn reclaim_allocator_memory() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: `malloc_trim(0)` is a standard thread-safe glibc call with no pointer arguments.
        unsafe { malloc_trim(0) != 0 }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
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
    Migration {
        version: 18,
        name: "018_user_preferences",
        sql: "
            CREATE TABLE IF NOT EXISTS user_preferences (
                user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                default_home TEXT NOT NULL DEFAULT 'projects' CHECK (default_home IN ('projects', 'mine')),
                avatar_color TEXT NOT NULL DEFAULT '#1d4ed8',
                avatar_initials TEXT NOT NULL DEFAULT '',
                timezone TEXT NOT NULL DEFAULT 'UTC',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );
        ",
    },
    Migration {
        version: 19,
        name: "019_projects_metadata_and_invite_grants",
        sql: "
            ALTER TABLE projects ADD COLUMN description TEXT NOT NULL DEFAULT '';
            ALTER TABLE projects ADD COLUMN icon TEXT NOT NULL DEFAULT 'folder';
            ALTER TABLE projects ADD COLUMN color TEXT NOT NULL DEFAULT '#1d4ed8';
            ALTER TABLE projects ADD COLUMN owner_user_id INTEGER REFERENCES users(id) ON DELETE RESTRICT;
            ALTER TABLE projects ADD COLUMN group_name TEXT NOT NULL DEFAULT '';
            ALTER TABLE projects ADD COLUMN start_date TEXT;
            ALTER TABLE projects ADD COLUMN end_date TEXT;
            ALTER TABLE projects ADD COLUMN timezone TEXT NOT NULL DEFAULT 'UTC';
            ALTER TABLE projects ADD COLUMN health_status TEXT NOT NULL DEFAULT 'normal';
            ALTER TABLE projects ADD COLUMN manual_progress INTEGER;
            ALTER TABLE projects ADD COLUMN manual_progress_note TEXT NOT NULL DEFAULT '';
            ALTER TABLE projects ADD COLUMN archived_at_ms INTEGER;
            ALTER TABLE projects ADD COLUMN deleted_at_ms INTEGER;
            ALTER TABLE projects ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
            CREATE TABLE IF NOT EXISTS invite_project_grants (
                invite_uid TEXT NOT NULL,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                role TEXT NOT NULL CHECK (role IN ('project_admin', 'editor', 'viewer')),
                PRIMARY KEY (invite_uid, project_id)
            );
        ",
    },
    Migration {
        version: 20,
        name: "020_user_project_prefs",
        sql: "
            CREATE TABLE IF NOT EXISTS user_project_prefs (
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                starred INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                last_visited_at_ms INTEGER,
                PRIMARY KEY (user_id, project_id)
            );
        ",
    },
    Migration {
        version: 21,
        name: "021_project_home_layouts",
        sql: "
            CREATE TABLE IF NOT EXISTS project_home_layouts (
                project_id INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
                layout_json TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                updated_by TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS user_project_module_collapse (
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                module_id TEXT NOT NULL,
                collapsed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (user_id, project_id, module_id)
            );
        ",
    },
    Migration {
        version: 22,
        name: "022_tasks_core",
        sql: "
            CREATE TABLE IF NOT EXISTS task_lists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                list_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_task_lists_project ON task_lists(project_id, sort_order);

            CREATE TABLE IF NOT EXISTS milestones (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                milestone_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                due_date TEXT,
                status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'completed')),
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_milestones_project ON milestones(project_id, due_date);

            CREATE TABLE IF NOT EXISTS task_tags (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tag_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                color TEXT NOT NULL DEFAULT '#2563eb',
                created_at_ms INTEGER NOT NULL,
                UNIQUE(project_id, name)
            );

            CREATE TABLE IF NOT EXISTS tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                list_id INTEGER REFERENCES task_lists(id) ON DELETE SET NULL,
                parent_task_id INTEGER REFERENCES tasks(id) ON DELETE CASCADE,
                milestone_id INTEGER REFERENCES milestones(id) ON DELETE SET NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'blocked', 'done')),
                prior_status TEXT,
                blocked_reason TEXT NOT NULL DEFAULT '',
                blocked_next_step TEXT NOT NULL DEFAULT '',
                is_cancelled INTEGER NOT NULL DEFAULT 0,
                cancelled_at_ms INTEGER,
                priority TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('low', 'medium', 'high', 'urgent')),
                assignee_uid TEXT,
                assignee_kind TEXT CHECK (assignee_kind IS NULL OR assignee_kind IN ('human', 'agent')),
                agent_exec_state TEXT,
                start_date TEXT,
                due_date TEXT,
                sort_order INTEGER NOT NULL DEFAULT 0,
                completed_at_ms INTEGER,
                created_by_uid TEXT NOT NULL,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER,
                version INTEGER NOT NULL DEFAULT 1
            );
            CREATE INDEX IF NOT EXISTS idx_tasks_project_list ON tasks(project_id, list_id, sort_order);
            CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
            CREATE INDEX IF NOT EXISTS idx_tasks_assignee ON tasks(assignee_uid, status);

            CREATE TABLE IF NOT EXISTS task_watchers (
                task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                watcher_uid TEXT NOT NULL,
                watcher_kind TEXT NOT NULL DEFAULT 'human' CHECK (watcher_kind IN ('human', 'agent')),
                PRIMARY KEY (task_id, watcher_uid)
            );

            CREATE TABLE IF NOT EXISTS task_tag_links (
                task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                tag_id INTEGER NOT NULL REFERENCES task_tags(id) ON DELETE CASCADE,
                PRIMARY KEY (task_id, tag_id)
            );
        ",
    },
    Migration {
        version: 23,
        name: "023_task_dependencies",
        sql: "
            CREATE TABLE IF NOT EXISTS task_dependencies (
                task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                depends_on_task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (task_id, depends_on_task_id),
                CHECK (task_id != depends_on_task_id)
            );
            CREATE INDEX IF NOT EXISTS idx_task_deps_predecessor ON task_dependencies(depends_on_task_id);
        ",
    },
    Migration {
        version: 24,
        name: "024_task_batch_ops",
        sql: "
            CREATE TABLE IF NOT EXISTS task_batch_ops (
                batch_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                actor_uid TEXT NOT NULL,
                op_kind TEXT NOT NULL,
                snapshots_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                undone_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_task_batch_project ON task_batch_ops(project_id, created_at_ms DESC);
        ",
    },
    Migration {
        version: 25,
        name: "025_task_recurrence",
        sql: "
            CREATE TABLE IF NOT EXISTS task_recurrence_series (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                series_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                list_id INTEGER REFERENCES task_lists(id) ON DELETE SET NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                priority TEXT NOT NULL DEFAULT 'medium' CHECK (priority IN ('low', 'medium', 'high', 'urgent')),
                assignee_uid TEXT,
                assignee_kind TEXT CHECK (assignee_kind IS NULL OR assignee_kind IN ('human', 'agent')),
                frequency TEXT NOT NULL CHECK (frequency IN ('daily', 'weekly', 'monthly', 'custom_days')),
                interval_value INTEGER NOT NULL DEFAULT 1 CHECK (interval_value >= 1),
                schedule_mode TEXT NOT NULL DEFAULT 'fixed_date' CHECK (schedule_mode IN ('fixed_date', 'after_completion')),
                anchor_day INTEGER,
                timezone TEXT NOT NULL DEFAULT 'UTC',
                next_due_date TEXT,
                status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'ended')),
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_recur_series_project ON task_recurrence_series(project_id, status);

            CREATE TABLE IF NOT EXISTS task_recurrence_instances (
                series_id INTEGER NOT NULL REFERENCES task_recurrence_series(id) ON DELETE CASCADE,
                cycle_key TEXT NOT NULL,
                task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (series_id, cycle_key)
            );

            ALTER TABLE tasks ADD COLUMN recurrence_series_uid TEXT;
            ALTER TABLE tasks ADD COLUMN recurrence_cycle_key TEXT;
        ",
    },
    Migration {
        version: 26,
        name: "026_comments_and_anchors",
        sql: "
            CREATE TABLE IF NOT EXISTS comments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                comment_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                parent_comment_id INTEGER REFERENCES comments(id) ON DELETE SET NULL,
                anchor_kind TEXT,
                anchor_ref TEXT,
                anchor_quote TEXT NOT NULL DEFAULT '',
                anchor_invalidated INTEGER NOT NULL DEFAULT 0,
                anchor_invalidated_reason TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL,
                author_uid TEXT NOT NULL,
                author_kind TEXT NOT NULL DEFAULT 'human',
                edited_at_ms INTEGER,
                deleted_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_comments_resource ON comments(project_id, resource_type, resource_uid, id);

            CREATE TABLE IF NOT EXISTS comment_mentions (
                comment_id INTEGER NOT NULL REFERENCES comments(id) ON DELETE CASCADE,
                mentioned_uid TEXT NOT NULL,
                mentioned_kind TEXT NOT NULL DEFAULT 'human',
                PRIMARY KEY (comment_id, mentioned_uid)
            );

            CREATE TABLE IF NOT EXISTS resource_watchers (
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                watcher_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (project_id, resource_type, resource_uid, watcher_uid)
            );
        ",
    },
    Migration {
        version: 27,
        name: "027_events_sse_and_notifications",
        sql: "
            CREATE TABLE IF NOT EXISTS stream_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                event_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER,
                project_uid TEXT,
                target_user_uid TEXT,
                topic TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_stream_events_proj ON stream_events(project_id, seq);
            CREATE INDEX IF NOT EXISTS idx_stream_events_target ON stream_events(target_user_uid, seq);

            CREATE TABLE IF NOT EXISTS notifications (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                notif_uid TEXT NOT NULL UNIQUE,
                recipient_uid TEXT NOT NULL,
                project_id INTEGER REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT,
                kind TEXT NOT NULL CHECK (kind IN ('assign', 'mention', 'reply', 'takeover', 'cancel', 'due_reminder')),
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                actor_uid TEXT NOT NULL,
                group_key TEXT NOT NULL,
                aggregate_count INTEGER NOT NULL DEFAULT 1,
                title TEXT NOT NULL,
                detail TEXT NOT NULL DEFAULT '',
                read_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_notifications_recipient ON notifications(recipient_uid, read_at_ms, updated_at_ms DESC);

            CREATE TABLE IF NOT EXISTS user_notification_prefs (
                user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                muted INTEGER NOT NULL DEFAULT 0,
                email_enabled INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS notification_email_outbox (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                notif_uid TEXT NOT NULL,
                recipient_uid TEXT NOT NULL,
                subject TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued',
                created_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 28,
        name: "028_activity_feed",
        sql: "
            CREATE TABLE IF NOT EXISTS activity_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                activity_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                actor_uid TEXT NOT NULL,
                actor_kind TEXT NOT NULL DEFAULT 'human',
                channel TEXT NOT NULL DEFAULT 'web',
                action TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                resource_version INTEGER NOT NULL DEFAULT 1,
                summary TEXT NOT NULL,
                batch_uid TEXT UNIQUE,
                batch_success_count INTEGER NOT NULL DEFAULT 0,
                batch_failed_count INTEGER NOT NULL DEFAULT 0,
                batch_items_json TEXT NOT NULL DEFAULT '[]',
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_activity_proj_time ON activity_entries(project_id, created_at_ms DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_activity_actor_time ON activity_entries(actor_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 29,
        name: "029_file_storage_core",
        sql: "
            CREATE TABLE IF NOT EXISTS file_blobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                blake3_hex TEXT NOT NULL UNIQUE,
                sha256_hex TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                rel_path TEXT NOT NULL,
                manifest_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS file_folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                parent_folder_id INTEGER REFERENCES file_folders(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_file_folders_proj ON file_folders(project_id, parent_folder_id);

            CREATE TABLE IF NOT EXISTS files (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                file_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                folder_id INTEGER REFERENCES file_folders(id) ON DELETE SET NULL,
                name TEXT NOT NULL,
                current_version INTEGER NOT NULL DEFAULT 1,
                current_version_uid TEXT NOT NULL,
                created_by_uid TEXT NOT NULL,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_files_proj_folder ON files(project_id, folder_id, name);

            CREATE TABLE IF NOT EXISTS file_versions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                version_uid TEXT NOT NULL UNIQUE,
                file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                version_no INTEGER NOT NULL,
                blob_id INTEGER NOT NULL REFERENCES file_blobs(id) ON DELETE RESTRICT,
                original_name TEXT NOT NULL,
                declared_mime TEXT NOT NULL DEFAULT '',
                detected_mime TEXT NOT NULL DEFAULT 'application/octet-stream',
                size_bytes INTEGER NOT NULL,
                blake3_hex TEXT NOT NULL,
                sha256_hex TEXT NOT NULL,
                storage_status TEXT NOT NULL DEFAULT 'stored' CHECK (storage_status IN ('stored', 'quarantined')),
                parse_status TEXT NOT NULL DEFAULT 'pending' CHECK (parse_status IN ('pending', 'ok', 'failed', 'unsupported', 'encrypted')),
                parse_error_reason TEXT NOT NULL DEFAULT '',
                preview_meta_json TEXT NOT NULL DEFAULT '{}',
                uploaded_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (file_id, version_no)
            );
            CREATE INDEX IF NOT EXISTS idx_file_versions_file ON file_versions(file_id, version_no DESC);

            CREATE TABLE IF NOT EXISTS file_derived_deps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                dep_uid TEXT NOT NULL UNIQUE,
                file_version_uid TEXT NOT NULL REFERENCES file_versions(version_uid) ON DELETE CASCADE,
                derived_kind TEXT NOT NULL,
                derived_rel_path TEXT NOT NULL,
                checksum_blake3 TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS file_references (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                file_uid TEXT NOT NULL,
                file_version_uid TEXT,
                target_type TEXT NOT NULL,
                target_uid TEXT NOT NULL,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (file_uid, target_type, target_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_file_refs_target ON file_references(project_id, target_type, target_uid);

            CREATE TABLE IF NOT EXISTS file_upload_sessions (
                session_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                folder_id INTEGER REFERENCES file_folders(id) ON DELETE SET NULL,
                file_name TEXT NOT NULL,
                declared_mime TEXT NOT NULL DEFAULT '',
                total_size_bytes INTEGER NOT NULL,
                chunk_size_bytes INTEGER NOT NULL,
                total_chunks INTEGER NOT NULL,
                expected_blake3 TEXT,
                idempotency_key TEXT,
                status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'completed', 'cancelled', 'expired')),
                published_file_uid TEXT,
                published_version_uid TEXT,
                created_by_uid TEXT NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS file_upload_chunks (
                session_uid TEXT NOT NULL REFERENCES file_upload_sessions(session_uid) ON DELETE CASCADE,
                chunk_index INTEGER NOT NULL,
                size_bytes INTEGER NOT NULL,
                blake3_hex TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (session_uid, chunk_index)
            );
        ",
    },
    Migration {
        version: 30,
        name: "030_documents_core",
        sql: "
            CREATE TABLE IF NOT EXISTS doc_documents (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                doc_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                folder_id INTEGER,
                title TEXT NOT NULL,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                is_template INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                current_version INTEGER NOT NULL DEFAULT 1,
                plain_text TEXT NOT NULL DEFAULT '',
                block_order_json TEXT NOT NULL DEFAULT '[]',
                created_by_uid TEXT NOT NULL,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_doc_documents_proj ON doc_documents(project_id, deleted_at_ms, is_pinned DESC, updated_at_ms DESC);

            CREATE TABLE IF NOT EXISTS doc_blocks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                block_uid TEXT NOT NULL,
                block_type TEXT NOT NULL,
                attrs_json TEXT NOT NULL DEFAULT '{}',
                content_json TEXT NOT NULL DEFAULT '[]',
                plain_text TEXT NOT NULL DEFAULT '',
                position INTEGER NOT NULL DEFAULT 0,
                content_hash TEXT NOT NULL,
                created_version INTEGER NOT NULL DEFAULT 1,
                updated_version INTEGER NOT NULL DEFAULT 1,
                deleted_at_version INTEGER,
                UNIQUE (doc_id, block_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_doc_blocks_doc_active ON doc_blocks(doc_id, deleted_at_version, position);

            CREATE TABLE IF NOT EXISTS doc_deltas (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                version_no INTEGER NOT NULL,
                base_version INTEGER NOT NULL,
                title TEXT NOT NULL,
                ops_json TEXT NOT NULL,
                author_uid TEXT NOT NULL,
                save_kind TEXT NOT NULL DEFAULT 'manual' CHECK (save_kind IN ('initial', 'manual', 'auto', 'named', 'restore')),
                snapshot_name TEXT,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (doc_id, version_no)
            );
            CREATE INDEX IF NOT EXISTS idx_doc_deltas_doc_ver ON doc_deltas(doc_id, version_no ASC);

            CREATE TABLE IF NOT EXISTS doc_snapshots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                version_no INTEGER NOT NULL,
                snapshot_name TEXT,
                compression TEXT NOT NULL DEFAULT 'zstd',
                compressed_blob BLOB NOT NULL,
                uncompressed_bytes INTEGER NOT NULL,
                blake3_hex TEXT NOT NULL,
                author_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (doc_id, version_no)
            );
            CREATE INDEX IF NOT EXISTS idx_doc_snapshots_doc_ver ON doc_snapshots(doc_id, version_no DESC);
        ",
    },
    Migration {
        version: 31,
        name: "031_document_org_links_comments",
        sql: "
            CREATE TABLE IF NOT EXISTS doc_folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                parent_folder_id INTEGER REFERENCES doc_folders(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_doc_folders_proj ON doc_folders(project_id, parent_folder_id, sort_order);

            CREATE TABLE IF NOT EXISTS doc_favorites (
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (user_id, doc_id)
            );

            CREATE TABLE IF NOT EXISTS doc_links (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                link_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                source_doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                source_block_uid TEXT,
                target_type TEXT NOT NULL CHECK (target_type IN ('document', 'task', 'record', 'view', 'workbook_range')),
                target_uid TEXT NOT NULL,
                ref_mode TEXT NOT NULL DEFAULT 'live' CHECK (ref_mode IN ('live', 'snapshot')),
                snapshot_version INTEGER,
                snapshot_title TEXT NOT NULL DEFAULT '',
                snapshot_excerpt TEXT NOT NULL DEFAULT '',
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_doc_links_src ON doc_links(source_doc_id);
            CREATE INDEX IF NOT EXISTS idx_doc_links_tgt ON doc_links(target_type, target_uid);

            CREATE TABLE IF NOT EXISTS doc_block_comments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                comment_uid TEXT NOT NULL UNIQUE,
                doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                block_uid TEXT NOT NULL,
                quote_excerpt TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL,
                author_uid TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved')),
                resolved_by_uid TEXT,
                resolved_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_doc_comments_doc ON doc_block_comments(doc_id, block_uid, created_at_ms);

            ALTER TABLE tasks ADD COLUMN description_rich_json TEXT NOT NULL DEFAULT '';
        ",
    },
    Migration {
        version: 32,
        name: "032_structured_tables_core",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_tables (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                table_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                primary_field_uid TEXT NOT NULL DEFAULT '',
                schema_version INTEGER NOT NULL DEFAULT 1,
                auto_number_seq INTEGER NOT NULL DEFAULT 0,
                created_by_uid TEXT NOT NULL,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_tables_project ON tbl_tables(project_id, deleted_at_ms, id);

            CREATE TABLE IF NOT EXISTS tbl_fields (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                field_uid TEXT NOT NULL UNIQUE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                field_type TEXT NOT NULL DEFAULT 'text',
                description TEXT NOT NULL DEFAULT '',
                position INTEGER NOT NULL DEFAULT 0,
                is_primary INTEGER NOT NULL DEFAULT 0,
                is_required INTEGER NOT NULL DEFAULT 0,
                is_unique INTEGER NOT NULL DEFAULT 0,
                is_indexed INTEGER NOT NULL DEFAULT 0,
                default_value_json TEXT,
                config_json TEXT NOT NULL DEFAULT '{}',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_fields_table ON tbl_fields(table_id, deleted_at_ms, position, id);

            CREATE TABLE IF NOT EXISTS tbl_records (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                record_uid TEXT NOT NULL UNIQUE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                version INTEGER NOT NULL DEFAULT 1,
                position INTEGER NOT NULL DEFAULT 0,
                values_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_records_table_cursor ON tbl_records(table_id, deleted_at_ms, id);

            CREATE TABLE IF NOT EXISTS tbl_typed_indexes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                field_id INTEGER NOT NULL REFERENCES tbl_fields(id) ON DELETE CASCADE,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                text_val TEXT,
                num_val REAL,
                int_val INTEGER,
                UNIQUE(field_id, record_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_typed_text ON tbl_typed_indexes(table_id, field_id, text_val, record_id);
            CREATE INDEX IF NOT EXISTS idx_tbl_typed_num ON tbl_typed_indexes(table_id, field_id, num_val, record_id);
            CREATE INDEX IF NOT EXISTS idx_tbl_typed_int ON tbl_typed_indexes(table_id, field_id, int_val, record_id);
        ",
    },
    Migration {
        version: crate::table_fields::MIGRATION_V033_VERSION,
        name: crate::table_fields::MIGRATION_V033_NAME,
        sql: crate::table_fields::MIGRATION_V033_SQL,
    },
    Migration {
        version: 34,
        name: "034_table_grid_layouts",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_grid_layouts (
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                layout_json TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY (table_id, user_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_records_table_pos ON tbl_records(table_id, deleted_at_ms, position, id);
        ",
    },
    Migration {
        version: 35,
        name: "035_table_views_detail_batch",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_record_comments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                comment_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                parent_comment_uid TEXT,
                body TEXT NOT NULL,
                author_uid TEXT NOT NULL,
                author_kind TEXT NOT NULL DEFAULT 'human' CHECK (author_kind IN ('human', 'agent')),
                edited_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_record_comments_record
                ON tbl_record_comments(table_id, record_id, deleted_at_ms, created_at_ms, id);

            CREATE TABLE IF NOT EXISTS tbl_record_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                history_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                version INTEGER NOT NULL,
                action TEXT NOT NULL CHECK (action IN (
                    'create',
                    'update',
                    'delete',
                    'restore',
                    'batch_update',
                    'kanban_move',
                    'calendar_reschedule',
                    'form_submit'
                )),
                changed_fields_json TEXT NOT NULL DEFAULT '[]',
                before_values_json TEXT NOT NULL DEFAULT '{}',
                after_values_json TEXT NOT NULL DEFAULT '{}',
                batch_job_uid TEXT,
                actor_uid TEXT NOT NULL,
                actor_kind TEXT NOT NULL DEFAULT 'human' CHECK (actor_kind IN ('human', 'agent')),
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_record_history_record
                ON tbl_record_history(table_id, record_id, version DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_tbl_record_history_batch
                ON tbl_record_history(batch_job_uid) WHERE batch_job_uid IS NOT NULL;

            CREATE TABLE IF NOT EXISTS tbl_record_attachments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                attachment_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                field_uid TEXT,
                file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                file_uid TEXT NOT NULL,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE(record_id, file_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_record_attachments_record
                ON tbl_record_attachments(table_id, record_id, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_tbl_record_attachments_file
                ON tbl_record_attachments(file_id);

            CREATE TABLE IF NOT EXISTS tbl_record_task_links (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                link_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                table_uid TEXT NOT NULL,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                task_uid TEXT NOT NULL,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE(record_id, task_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_record_task_links_record
                ON tbl_record_task_links(table_id, record_id, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_tbl_record_task_links_task
                ON tbl_record_task_links(task_id, created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS tbl_views (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                view_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                view_type TEXT NOT NULL DEFAULT 'grid' CHECK (view_type IN (
                    'grid',
                    'kanban',
                    'calendar',
                    'gallery',
                    'form'
                )),
                scope TEXT NOT NULL DEFAULT 'shared' CHECK (scope IN ('shared', 'personal')),
                owner_uid TEXT NOT NULL,
                config_json TEXT NOT NULL DEFAULT '{}',
                position INTEGER NOT NULL DEFAULT 0,
                is_default INTEGER NOT NULL DEFAULT 0,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                allow_editor_update INTEGER NOT NULL DEFAULT 0,
                created_by_uid TEXT NOT NULL,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_views_table_scope
                ON tbl_views(table_id, deleted_at_ms, scope, owner_uid, position, id);

            CREATE TABLE IF NOT EXISTS tbl_view_user_prefs (
                view_id INTEGER NOT NULL REFERENCES tbl_views(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                user_uid TEXT NOT NULL,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                is_default INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY (view_id, user_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_view_user_prefs_table_user
                ON tbl_view_user_prefs(table_id, user_uid, is_default, is_favorite);

            CREATE TABLE IF NOT EXISTS tbl_batch_jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                table_uid TEXT NOT NULL,
                schema_version INTEGER NOT NULL,
                scope TEXT NOT NULL CHECK (scope IN ('current_page', 'selected', 'all_filtered')),
                view_uid TEXT,
                filter_spec_json TEXT,
                patch_values_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'previewed' CHECK (status IN (
                    'previewed',
                    'committed',
                    'partial_failed',
                    'failed',
                    'expired'
                )),
                total_count INTEGER NOT NULL DEFAULT 0,
                succeeded_count INTEGER NOT NULL DEFAULT 0,
                failed_count INTEGER NOT NULL DEFAULT 0,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                committed_at_ms INTEGER,
                expires_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_batch_jobs_table_actor
                ON tbl_batch_jobs(table_id, created_by_uid, created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS tbl_batch_job_items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES tbl_batch_jobs(id) ON DELETE CASCADE,
                item_index INTEGER NOT NULL,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                expected_version INTEGER NOT NULL,
                before_values_json TEXT NOT NULL DEFAULT '{}',
                after_values_json TEXT NOT NULL DEFAULT '{}',
                diff_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN (
                    'pending',
                    'succeeded',
                    'failed',
                    'skipped'
                )),
                error_code TEXT,
                error_message TEXT,
                retry_count INTEGER NOT NULL DEFAULT 0,
                applied_version INTEGER,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE(job_id, record_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_batch_job_items_job_status
                ON tbl_batch_job_items(job_id, status, item_index);

            CREATE TABLE IF NOT EXISTS tbl_form_submissions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                submission_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                view_id INTEGER NOT NULL REFERENCES tbl_views(id) ON DELETE CASCADE,
                view_uid TEXT NOT NULL,
                idempotency_key TEXT NOT NULL,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                receipt_code TEXT NOT NULL,
                submitted_by_uid TEXT NOT NULL,
                payload_json TEXT NOT NULL DEFAULT '{}',
                created_at_ms INTEGER NOT NULL,
                UNIQUE(table_id, view_uid, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_form_submissions_view
                ON tbl_form_submissions(table_id, view_id, created_at_ms DESC);
        ",
    },
    Migration {
        version: 36,
        name: "036_table_relations_formulas_docrefs",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_relation_defs (
                relation_field_id INTEGER PRIMARY KEY REFERENCES tbl_fields(id) ON DELETE CASCADE,
                relation_field_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                source_table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                target_table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                cardinality TEXT NOT NULL CHECK (cardinality IN ('one_to_one', 'one_to_many', 'many_to_one', 'many_to_many')),
                is_bidirectional INTEGER NOT NULL DEFAULT 0 CHECK (is_bidirectional IN (0, 1)),
                inverse_field_id INTEGER REFERENCES tbl_fields(id) ON DELETE SET NULL,
                inverse_field_uid TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_defs_project
                ON tbl_relation_defs(project_id, source_table_id, target_table_id);
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_defs_target
                ON tbl_relation_defs(target_table_id);

            CREATE TABLE IF NOT EXISTS tbl_relation_links (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                relation_field_id INTEGER NOT NULL REFERENCES tbl_fields(id) ON DELETE CASCADE,
                relation_field_uid TEXT NOT NULL,
                source_table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                source_record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                source_record_uid TEXT NOT NULL,
                target_table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                target_record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                target_record_uid TEXT NOT NULL,
                stale_flag INTEGER NOT NULL DEFAULT 0 CHECK (stale_flag IN (0, 1)),
                stale_reason TEXT NOT NULL DEFAULT '',
                position INTEGER NOT NULL DEFAULT 0,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (relation_field_id, source_record_id, target_record_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_links_src
                ON tbl_relation_links(relation_field_id, source_record_id, stale_flag, position, id);
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_links_tgt
                ON tbl_relation_links(relation_field_id, target_record_id, stale_flag);
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_links_tgt_record
                ON tbl_relation_links(target_record_id, stale_flag);
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_links_tgt_uid
                ON tbl_relation_links(target_record_uid, stale_flag);
            CREATE INDEX IF NOT EXISTS idx_tbl_rel_links_src_record
                ON tbl_relation_links(source_record_id, stale_flag);

            CREATE TABLE IF NOT EXISTS tbl_formula_defs (
                formula_field_id INTEGER PRIMARY KEY REFERENCES tbl_fields(id) ON DELETE CASCADE,
                formula_field_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                expression_canonical TEXT NOT NULL,
                expression_display TEXT NOT NULL,
                ast_json TEXT NOT NULL,
                inferred_type TEXT NOT NULL DEFAULT 'any',
                currency_code TEXT,
                depends_on_sensitive INTEGER NOT NULL DEFAULT 0 CHECK (depends_on_sensitive IN (0, 1)),
                schema_version INTEGER NOT NULL DEFAULT 1,
                updated_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_formula_defs_table
                ON tbl_formula_defs(table_id);

            CREATE TABLE IF NOT EXISTS tbl_formula_deps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                consumer_table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                consumer_field_id INTEGER NOT NULL REFERENCES tbl_fields(id) ON DELETE CASCADE,
                consumer_field_uid TEXT NOT NULL,
                dependency_table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                dependency_field_id INTEGER NOT NULL REFERENCES tbl_fields(id) ON DELETE CASCADE,
                dependency_field_uid TEXT NOT NULL,
                dep_kind TEXT NOT NULL CHECK (dep_kind IN ('formula', 'lookup', 'rollup', 'relation')),
                via_relation_field_id INTEGER REFERENCES tbl_fields(id) ON DELETE CASCADE,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (consumer_field_id, dependency_field_id, dep_kind)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_formula_deps_dep
                ON tbl_formula_deps(dependency_field_id, consumer_field_id);
            CREATE INDEX IF NOT EXISTS idx_tbl_formula_deps_consumer
                ON tbl_formula_deps(consumer_field_id);
            CREATE INDEX IF NOT EXISTS idx_tbl_formula_deps_project
                ON tbl_formula_deps(project_id);

            CREATE TABLE IF NOT EXISTS tbl_recalc_seq (
                project_id INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
                last_seq INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS tbl_computed_cache (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                field_id INTEGER NOT NULL REFERENCES tbl_fields(id) ON DELETE CASCADE,
                field_uid TEXT NOT NULL,
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                recalc_seq INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'fresh' CHECK (status IN ('fresh', 'stale', 'error')),
                value_json TEXT NOT NULL DEFAULT 'null',
                value_type TEXT NOT NULL DEFAULT 'null',
                currency_code TEXT,
                last_valid_value_json TEXT,
                last_valid_type TEXT,
                last_valid_currency_code TEXT,
                last_valid_at_ms INTEGER,
                last_valid_seq INTEGER,
                error_code TEXT NOT NULL DEFAULT '',
                error_detail TEXT NOT NULL DEFAULT '',
                depends_on_sensitive INTEGER NOT NULL DEFAULT 0 CHECK (depends_on_sensitive IN (0, 1)),
                computed_at_ms INTEGER NOT NULL,
                UNIQUE (field_id, record_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_computed_record
                ON tbl_computed_cache(table_id, record_id);
            CREATE INDEX IF NOT EXISTS idx_tbl_computed_field_status
                ON tbl_computed_cache(field_id, status);
            CREATE INDEX IF NOT EXISTS idx_tbl_computed_seq
                ON tbl_computed_cache(field_id, record_id, recalc_seq);

            CREATE TABLE IF NOT EXISTS doc_table_refs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ref_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                doc_id INTEGER NOT NULL REFERENCES doc_documents(id) ON DELETE CASCADE,
                doc_uid TEXT NOT NULL,
                block_uid TEXT NOT NULL,
                target_kind TEXT NOT NULL CHECK (target_kind IN ('record', 'view')),
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                table_uid TEXT NOT NULL,
                target_uid TEXT NOT NULL,
                ref_mode TEXT NOT NULL DEFAULT 'live' CHECK (ref_mode IN ('live', 'snapshot')),
                source_version INTEGER NOT NULL DEFAULT 1,
                schema_version INTEGER NOT NULL DEFAULT 1,
                snapshot_json TEXT NOT NULL DEFAULT '{}',
                snapshot_hash TEXT NOT NULL DEFAULT '',
                referenced_fields_json TEXT NOT NULL DEFAULT '[]',
                captured_by_uid TEXT NOT NULL,
                captured_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_doc_table_refs_doc
                ON doc_table_refs(doc_id, block_uid);
            CREATE INDEX IF NOT EXISTS idx_doc_table_refs_target
                ON doc_table_refs(target_kind, target_uid);
            CREATE INDEX IF NOT EXISTS idx_doc_table_refs_table
                ON doc_table_refs(project_id, table_id);
        ",
    },
    Migration {
        version: 37,
        name: "037_workbooks_core",
        sql: "
            CREATE TABLE IF NOT EXISTS wb_workbooks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workbook_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                date_system TEXT NOT NULL DEFAULT '1900' CHECK (date_system IN ('1900', '1904')),
                current_version INTEGER NOT NULL DEFAULT 1,
                active_sheet_uid TEXT NOT NULL DEFAULT '',
                source_file_uid TEXT,
                metadata_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_by_uid TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_wb_workbooks_project
                ON wb_workbooks(project_id, deleted_at_ms, updated_at_ms DESC);

            CREATE TABLE IF NOT EXISTS wb_sheets (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                sheet_uid TEXT NOT NULL UNIQUE,
                workbook_id INTEGER NOT NULL REFERENCES wb_workbooks(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                position INTEGER NOT NULL DEFAULT 0,
                hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
                tab_color TEXT,
                frozen_rows INTEGER NOT NULL DEFAULT 0,
                frozen_cols INTEGER NOT NULL DEFAULT 0,
                grid_meta_json TEXT NOT NULL DEFAULT '{}',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (workbook_id, name)
            );
            CREATE INDEX IF NOT EXISTS idx_wb_sheets_wb
                ON wb_sheets(workbook_id, position, id);

            CREATE TABLE IF NOT EXISTS wb_chunks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workbook_id INTEGER NOT NULL REFERENCES wb_workbooks(id) ON DELETE CASCADE,
                sheet_uid TEXT NOT NULL,
                chunk_row INTEGER NOT NULL,
                chunk_col INTEGER NOT NULL,
                version INTEGER NOT NULL,
                cells_json TEXT NOT NULL DEFAULT '{}',
                non_empty_count INTEGER NOT NULL DEFAULT 0,
                content_hash TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (workbook_id, sheet_uid, chunk_row, chunk_col, version)
            );
            CREATE INDEX IF NOT EXISTS idx_wb_chunks_lookup
                ON wb_chunks(workbook_id, sheet_uid, chunk_row, chunk_col, version DESC);

            CREATE TABLE IF NOT EXISTS wb_chunk_pointers (
                workbook_id INTEGER NOT NULL REFERENCES wb_workbooks(id) ON DELETE CASCADE,
                sheet_uid TEXT NOT NULL,
                chunk_row INTEGER NOT NULL,
                chunk_col INTEGER NOT NULL,
                chunk_id INTEGER NOT NULL REFERENCES wb_chunks(id) ON DELETE CASCADE,
                PRIMARY KEY (workbook_id, sheet_uid, chunk_row, chunk_col)
            );

            CREATE TABLE IF NOT EXISTS wb_ops (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                op_uid TEXT NOT NULL UNIQUE,
                workbook_id INTEGER NOT NULL REFERENCES wb_workbooks(id) ON DELETE CASCADE,
                version INTEGER NOT NULL,
                actor_uid TEXT NOT NULL,
                op_type TEXT NOT NULL,
                payload_json TEXT NOT NULL DEFAULT '{}',
                affected_chunks_json TEXT NOT NULL DEFAULT '[]',
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_wb_ops_wb
                ON wb_ops(workbook_id, version DESC, id DESC);

            CREATE TABLE IF NOT EXISTS wb_versions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                version_uid TEXT NOT NULL UNIQUE,
                workbook_id INTEGER NOT NULL REFERENCES wb_workbooks(id) ON DELETE CASCADE,
                version INTEGER NOT NULL,
                label TEXT,
                manifest_json TEXT NOT NULL,
                dataset_hash TEXT NOT NULL,
                is_full_snapshot INTEGER NOT NULL DEFAULT 0 CHECK (is_full_snapshot IN (0, 1)),
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (workbook_id, version)
            );
            CREATE INDEX IF NOT EXISTS idx_wb_versions_wb
                ON wb_versions(workbook_id, version DESC);

            CREATE TABLE IF NOT EXISTS wb_named_ranges (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workbook_id INTEGER NOT NULL REFERENCES wb_workbooks(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                scope_sheet_uid TEXT,
                ref_expr TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (workbook_id, name, scope_sheet_uid)
            );
        ",
    },
    Migration {
        version: 38,
        name: "038_data_exchange_policies_derivations_import_sessions",
        sql: "
            CREATE TABLE IF NOT EXISTS file_access_policies (
                file_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                uploader_uid TEXT NOT NULL,
                original_access TEXT NOT NULL DEFAULT 'uploader_and_admin'
                    CHECK (original_access IN ('uploader_and_admin', 'project_members', 'restricted')),
                preview_access TEXT NOT NULL DEFAULT 'uploader_and_admin'
                    CHECK (preview_access IN ('uploader_and_admin', 'project_members', 'restricted')),
                unsanitized_copy_access TEXT NOT NULL DEFAULT 'uploader_and_admin'
                    CHECK (unsanitized_copy_access IN ('uploader_and_admin', 'project_members', 'restricted')),
                handling_mode TEXT NOT NULL DEFAULT 'archive_only'
                    CHECK (handling_mode IN ('archive_only', 'workbook_open', 'table_import', 'ai_analyze')),
                sharing_suspended INTEGER NOT NULL DEFAULT 0 CHECK (sharing_suspended IN (0, 1)),
                suspended_reason TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_file_access_policies_project
                ON file_access_policies(project_id, file_uid);

            CREATE TABLE IF NOT EXISTS file_derivations (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                derivation_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                source_file_uid TEXT NOT NULL,
                source_version_uid TEXT NOT NULL,
                source_sha256 TEXT NOT NULL,
                derivation_kind TEXT NOT NULL CHECK (derivation_kind IN (
                    'archive_only',
                    'workbook_copy',
                    'table_import_session',
                    'structured_table',
                    'exported_csv',
                    'exported_xlsx',
                    'view_workbook'
                )),
                target_uid TEXT NOT NULL,
                copy_access TEXT NOT NULL DEFAULT 'uploader_and_admin'
                    CHECK (copy_access IN ('uploader_and_admin', 'project_members', 'restricted')),
                is_sanitized INTEGER NOT NULL DEFAULT 0 CHECK (is_sanitized IN (0, 1)),
                sharing_suspended INTEGER NOT NULL DEFAULT 0 CHECK (sharing_suspended IN (0, 1)),
                suspended_reason TEXT,
                meta_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_file_derivations_source
                ON file_derivations(project_id, source_file_uid, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_file_derivations_target
                ON file_derivations(project_id, derivation_kind, target_uid);

            CREATE TABLE IF NOT EXISTS tbl_import_sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                source_kind TEXT NOT NULL CHECK (source_kind IN ('file', 'workbook_range')),
                source_file_uid TEXT,
                source_version_uid TEXT,
                source_sha256 TEXT,
                source_workbook_uid TEXT,
                source_format TEXT NOT NULL CHECK (source_format IN ('csv', 'xlsx', 'workbook_range')),
                target_mode TEXT NOT NULL CHECK (target_mode IN ('new_table', 'existing_table')),
                target_table_uid TEXT,
                target_table_name TEXT,
                status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN (
                    'draft',
                    'configured',
                    'planned',
                    'publishing',
                    'published',
                    'partial_published',
                    'cancelled',
                    'rolled_back',
                    'failed'
                )),
                config_json TEXT NOT NULL DEFAULT '{}',
                plan_json TEXT NOT NULL DEFAULT '{}',
                report_json TEXT NOT NULL DEFAULT '{}',
                batch_uid TEXT,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                cancelled_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_import_sessions_project
                ON tbl_import_sessions(project_id, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_tbl_import_sessions_source
                ON tbl_import_sessions(project_id, source_file_uid);
        ",
    },
    Migration {
        version: 39,
        name: "039_search_fts5_index",
        sql: "
            CREATE TABLE IF NOT EXISTS search_index_meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                index_version INTEGER NOT NULL DEFAULT 1,
                last_rebuilt_at_ms INTEGER NOT NULL DEFAULT 0,
                last_sync_at_ms INTEGER NOT NULL DEFAULT 0,
                embedding_enabled INTEGER NOT NULL DEFAULT 0 CHECK (embedding_enabled IN (0, 1))
            );
            INSERT OR IGNORE INTO search_index_meta (id, index_version, last_rebuilt_at_ms, last_sync_at_ms, embedding_enabled)
            VALUES (1, 1, 0, 0, 0);

            CREATE TABLE IF NOT EXISTS search_index_items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                item_key TEXT NOT NULL UNIQUE,
                resource_type TEXT NOT NULL CHECK (resource_type IN (
                    'project', 'task', 'comment', 'doc', 'table', 'record', 'workbook', 'file'
                )),
                resource_uid TEXT NOT NULL,
                parent_uid TEXT NOT NULL DEFAULT '',
                project_id INTEGER NOT NULL,
                project_uid TEXT NOT NULL,
                content_version INTEGER NOT NULL DEFAULT 1,
                location_anchor TEXT NOT NULL DEFAULT '',
                title_raw TEXT NOT NULL DEFAULT '',
                body_raw TEXT NOT NULL DEFAULT '',
                title_tokens TEXT NOT NULL DEFAULT '',
                body_tokens TEXT NOT NULL DEFAULT '',
                author_uid TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL DEFAULT 0,
                index_version INTEGER NOT NULL DEFAULT 1,
                indexed_at_ms INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_search_items_project_type
                ON search_index_items(project_id, resource_type, updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_search_items_resource
                ON search_index_items(resource_type, resource_uid);

            CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(
                title_tokens,
                body_tokens,
                content='search_index_items',
                content_rowid='id',
                tokenize='unicode61 remove_diacritics 0'
            );

            CREATE TRIGGER IF NOT EXISTS trg_search_items_ai AFTER INSERT ON search_index_items BEGIN
                INSERT INTO search_fts(rowid, title_tokens, body_tokens)
                VALUES (new.id, new.title_tokens, new.body_tokens);
            END;

            CREATE TRIGGER IF NOT EXISTS trg_search_items_ad AFTER DELETE ON search_index_items BEGIN
                INSERT INTO search_fts(search_fts, rowid, title_tokens, body_tokens)
                VALUES ('delete', old.id, old.title_tokens, old.body_tokens);
            END;

            CREATE TRIGGER IF NOT EXISTS trg_search_items_au AFTER UPDATE ON search_index_items BEGIN
                INSERT INTO search_fts(search_fts, rowid, title_tokens, body_tokens)
                VALUES ('delete', old.id, old.title_tokens, old.body_tokens);
                INSERT INTO search_fts(rowid, title_tokens, body_tokens)
                VALUES (new.id, new.title_tokens, new.body_tokens);
            END;
        ",
    },
    Migration {
        version: 40,
        name: "040_project_home_templates",
        sql: "
            CREATE TABLE IF NOT EXISTS project_home_templates (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                template_uid TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                layout_json TEXT NOT NULL,
                source_project_uid TEXT,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_home_templates_updated
                ON project_home_templates(updated_at_ms DESC);
        ",
    },
    Migration {
        version: 42,
        name: "042_ai_models",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_outbound_targets (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                target_uid TEXT NOT NULL UNIQUE,
                host TEXT NOT NULL,
                port INTEGER NOT NULL,
                allow_http INTEGER NOT NULL DEFAULT 0,
                allow_private_ip INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'approved' CHECK (status IN ('approved', 'revoked')),
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (host, port)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_outbound_targets_status
                ON ai_outbound_targets(status, host, port);

            CREATE TABLE IF NOT EXISTS ai_models (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                model_uid TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                adapter_kind TEXT NOT NULL DEFAULT 'openai_compatible' CHECK (adapter_kind IN ('openai_compatible', 'anthropic_native', 'gemini_native')),
                base_url TEXT NOT NULL,
                model_id TEXT NOT NULL,
                secret_uid TEXT NOT NULL,
                key_fingerprint TEXT NOT NULL,
                key_version INTEGER NOT NULL DEFAULT 1,
                context_window_tokens INTEGER NOT NULL DEFAULT 32768,
                timeout_ms INTEGER NOT NULL DEFAULT 30000,
                enabled INTEGER NOT NULL DEFAULT 1,
                is_default INTEGER NOT NULL DEFAULT 0,
                daily_token_limit INTEGER NOT NULL DEFAULT 0,
                monthly_token_limit INTEGER NOT NULL DEFAULT 0,
                allowed_member_mode TEXT NOT NULL DEFAULT 'all' CHECK (allowed_member_mode IN ('all', 'restricted')),
                capabilities_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_models_enabled
                ON ai_models(enabled, is_default DESC, updated_at_ms DESC);

            CREATE TABLE IF NOT EXISTS ai_model_member_access (
                model_uid TEXT NOT NULL REFERENCES ai_models(model_uid) ON DELETE CASCADE,
                user_uid TEXT NOT NULL,
                PRIMARY KEY (model_uid, user_uid)
            );

            CREATE TABLE IF NOT EXISTS ai_model_routing (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                route_uid TEXT NOT NULL UNIQUE,
                scope_type TEXT NOT NULL CHECK (scope_type IN ('global', 'project')),
                project_uid TEXT NOT NULL DEFAULT '',
                purpose TEXT NOT NULL CHECK (purpose IN ('chat', 'vision', 'embedding', 'automation')),
                model_uid TEXT NOT NULL REFERENCES ai_models(model_uid) ON DELETE CASCADE,
                updated_by_uid TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (scope_type, project_uid, purpose)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_model_routing_scope
                ON ai_model_routing(scope_type, project_uid, purpose);

            CREATE TABLE IF NOT EXISTS ai_model_runs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_uid TEXT NOT NULL UNIQUE,
                request_id TEXT NOT NULL,
                actor_uid TEXT NOT NULL,
                project_uid TEXT NOT NULL DEFAULT '',
                purpose TEXT NOT NULL,
                model_uid TEXT NOT NULL,
                adapter_kind TEXT NOT NULL,
                target_host TEXT NOT NULL,
                output_locale TEXT NOT NULL DEFAULT 'zh-CN',
                status TEXT NOT NULL CHECK (status IN ('streaming', 'completed', 'stopped', 'failed', 'quota_exceeded', 'rejected')),
                draft_text TEXT NOT NULL DEFAULT '',
                partial_output TEXT NOT NULL DEFAULT '',
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                error_code TEXT NOT NULL DEFAULT '',
                error_detail_redacted TEXT NOT NULL DEFAULT '',
                idempotency_key TEXT,
                created_at_ms INTEGER NOT NULL,
                finished_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_ai_model_runs_actor_created
                ON ai_model_runs(actor_uid, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_ai_model_runs_model_created
                ON ai_model_runs(model_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 43,
        name: "043_ai_context_sessions",
        sql: "
            CREATE TABLE IF NOT EXISTS project_ai_configs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL UNIQUE REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL UNIQUE,
                background TEXT NOT NULL DEFAULT '',
                role_prompt TEXT NOT NULL DEFAULT '',
                glossary_json TEXT NOT NULL DEFAULT '[]',
                default_model_uid TEXT,
                reference_doc_uids_json TEXT NOT NULL DEFAULT '[]',
                prompt_templates_json TEXT NOT NULL DEFAULT '[]',
                project_rules TEXT NOT NULL DEFAULT '',
                allowed_content_policy_json TEXT NOT NULL DEFAULT '{}',
                allowed_actions_policy_json TEXT NOT NULL DEFAULT '{}',
                outbound_data_policy_json TEXT NOT NULL DEFAULT '{}',
                updated_by_uid TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                version INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS ai_sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_uid TEXT NOT NULL UNIQUE,
                owner_uid TEXT NOT NULL,
                project_uid TEXT NOT NULL,
                extra_project_uids_json TEXT NOT NULL DEFAULT '[]',
                title TEXT NOT NULL DEFAULT '',
                model_uid TEXT,
                purpose TEXT NOT NULL DEFAULT 'chat',
                visibility TEXT NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'team_published')),
                draft_text TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'active',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_sessions_owner_project
                ON ai_sessions(owner_uid, project_uid, updated_at_ms DESC);

            CREATE TABLE IF NOT EXISTS ai_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                message_uid TEXT NOT NULL UNIQUE,
                session_uid TEXT NOT NULL REFERENCES ai_sessions(session_uid) ON DELETE CASCADE,
                role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system')),
                content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'completed',
                error_code TEXT NOT NULL DEFAULT '',
                model_uid TEXT,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                request_locale TEXT NOT NULL DEFAULT 'zh-CN',
                disclosure_snapshot_json TEXT NOT NULL DEFAULT '{}',
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_messages_session
                ON ai_messages(session_uid, id ASC);

            CREATE TABLE IF NOT EXISTS ai_session_references (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ref_uid TEXT NOT NULL UNIQUE,
                session_uid TEXT NOT NULL REFERENCES ai_sessions(session_uid) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                source_version TEXT NOT NULL DEFAULT '1',
                selection_json TEXT NOT NULL DEFAULT '{}',
                included INTEGER NOT NULL DEFAULT 1,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_session_refs_session
                ON ai_session_references(session_uid, included, id ASC);
        ",
    },
    Migration {
        version: 44,
        name: "044_ai_embeddings_analysis_plans",
        sql: "
            CREATE TABLE IF NOT EXISTS embedding_index_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                enabled INTEGER NOT NULL DEFAULT 0,
                active_model_uid TEXT NOT NULL DEFAULT '',
                active_dimensions INTEGER NOT NULL DEFAULT 0,
                index_version INTEGER NOT NULL DEFAULT 1,
                updated_by_uid TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO embedding_index_state (id) VALUES (1);

            CREATE TABLE IF NOT EXISTS search_embedding_chunks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chunk_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                source_version INTEGER NOT NULL DEFAULT 1,
                chunk_index INTEGER NOT NULL DEFAULT 0,
                model_uid TEXT NOT NULL,
                dimensions INTEGER NOT NULL,
                content_hash TEXT NOT NULL,
                snippet_text TEXT NOT NULL,
                location_json TEXT NOT NULL DEFAULT '{}',
                vector_blob BLOB NOT NULL,
                vector_norm REAL NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_emb_chunks_scope
                ON search_embedding_chunks(project_id, model_uid, dimensions, resource_type, resource_uid, source_version);

            CREATE TABLE IF NOT EXISTS ai_file_analyses (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                analysis_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                source_file_uid TEXT NOT NULL,
                source_version_uid TEXT NOT NULL DEFAULT '',
                source_sha256 TEXT NOT NULL DEFAULT '',
                session_uid TEXT,
                analysis_kind TEXT NOT NULL,
                ocr_authorized INTEGER NOT NULL DEFAULT 0,
                vision_model_uid TEXT,
                status TEXT NOT NULL,
                extracted_text TEXT NOT NULL DEFAULT '',
                read_locators_json TEXT NOT NULL DEFAULT '[]',
                unread_pages_json TEXT NOT NULL DEFAULT '[]',
                unparsed_reason TEXT NOT NULL DEFAULT '',
                sensitive_field_refs_json TEXT NOT NULL DEFAULT '[]',
                sharing_suspended INTEGER NOT NULL DEFAULT 0,
                suspended_reason TEXT NOT NULL DEFAULT '',
                verified_by_uid TEXT,
                verified_at_ms INTEGER,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ai_tool_calls (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                call_uid TEXT NOT NULL UNIQUE,
                project_uid TEXT NOT NULL DEFAULT '',
                session_uid TEXT,
                run_uid TEXT,
                channel TEXT NOT NULL,
                initiator_uid TEXT NOT NULL,
                executor_uid TEXT NOT NULL,
                tool_name TEXT NOT NULL,
                tool_category TEXT NOT NULL,
                args_json TEXT NOT NULL DEFAULT '{}',
                scope_json TEXT NOT NULL DEFAULT '{}',
                decision TEXT NOT NULL,
                denial_code TEXT NOT NULL DEFAULT '',
                denial_reason TEXT NOT NULL DEFAULT '',
                result_summary_json TEXT NOT NULL DEFAULT '{}',
                audit_request_id TEXT NOT NULL DEFAULT '',
                created_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ai_drafts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                draft_uid TEXT NOT NULL UNIQUE,
                project_uid TEXT NOT NULL,
                session_uid TEXT,
                owner_uid TEXT NOT NULL,
                target_kind TEXT NOT NULL,
                target_uid TEXT,
                proposed_location_json TEXT NOT NULL DEFAULT '{}',
                content_json TEXT NOT NULL DEFAULT '{}',
                source_refs_json TEXT NOT NULL DEFAULT '[]',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ai_change_plans (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                plan_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                session_uid TEXT,
                initiator_uid TEXT NOT NULL,
                executor_uid TEXT NOT NULL,
                channel TEXT NOT NULL DEFAULT 'builtin_ai',
                title TEXT NOT NULL,
                summary_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'draft',
                scope_json TEXT NOT NULL DEFAULT '{}',
                input_versions_json TEXT NOT NULL DEFAULT '[]',
                target_versions_json TEXT NOT NULL DEFAULT '[]',
                impact_summary_json TEXT NOT NULL DEFAULT '{}',
                conflict_details_json TEXT NOT NULL DEFAULT '{}',
                plan_hash TEXT NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ai_change_plan_items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                item_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT NOT NULL REFERENCES ai_change_plans(plan_uid) ON DELETE CASCADE,
                seq_no INTEGER NOT NULL,
                resource_kind TEXT NOT NULL,
                resource_uid TEXT,
                action_kind TEXT NOT NULL,
                risk_level TEXT NOT NULL DEFAULT 'normal',
                selected INTEGER NOT NULL DEFAULT 1,
                item_status TEXT NOT NULL DEFAULT 'active',
                depends_on_json TEXT NOT NULL DEFAULT '[]',
                source_refs_json TEXT NOT NULL DEFAULT '[]',
                expected_version INTEGER,
                before_json TEXT NOT NULL DEFAULT '{}',
                after_json TEXT NOT NULL DEFAULT '{}',
                diff_fields_json TEXT NOT NULL DEFAULT '[]',
                impact_json TEXT NOT NULL DEFAULT '{}',
                conflict_json TEXT NOT NULL DEFAULT '{}',
                updated_at_ms INTEGER NOT NULL
            );
        ",
    },
    Migration {
        version: 45,
        name: "045_ai_approvals",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_approvals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                approval_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT NOT NULL REFERENCES ai_change_plans(plan_uid) ON DELETE CASCADE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                approval_kind TEXT NOT NULL DEFAULT 'write_approval' CHECK (approval_kind IN ('write_approval')),
                channel TEXT NOT NULL DEFAULT 'builtin_ai',
                initiator_uid TEXT NOT NULL,
                initiator_kind TEXT NOT NULL DEFAULT 'human',
                executor_uid TEXT NOT NULL,
                executor_kind TEXT NOT NULL DEFAULT 'human',
                bound_plan_hash TEXT NOT NULL,
                bound_input_versions_json TEXT NOT NULL DEFAULT '[]',
                bound_target_versions_json TEXT NOT NULL DEFAULT '[]',
                bound_active_item_uids_json TEXT NOT NULL DEFAULT '[]',
                required_permission_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','rejected','revoked','expired','superseded','consumed')),
                decision_mode TEXT NOT NULL DEFAULT 'manual' CHECK (decision_mode IN ('manual','pre_authorized')),
                preauth_uid TEXT,
                decided_by_uid TEXT,
                decided_by_kind TEXT,
                decision_reason TEXT NOT NULL DEFAULT '',
                lock_verified_at_ms INTEGER,
                verified_resource_keys_json TEXT NOT NULL DEFAULT '[]',
                consumed_by_run_uid TEXT,
                consumed_at_ms INTEGER,
                expires_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                decided_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_ai_approvals_project_status
                ON ai_approvals(project_id, status, expires_at_ms);
            CREATE INDEX IF NOT EXISTS idx_ai_approvals_plan
                ON ai_approvals(plan_uid, created_at_ms DESC);

            CREATE TABLE notifications_v045 (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                notif_uid TEXT NOT NULL UNIQUE,
                recipient_uid TEXT NOT NULL,
                project_id INTEGER REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT,
                kind TEXT NOT NULL CHECK (kind IN ('assign', 'mention', 'reply', 'takeover', 'cancel', 'due_reminder', 'ai_pending_approval', 'ai_approval_decided')),
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                actor_uid TEXT NOT NULL,
                group_key TEXT NOT NULL,
                aggregate_count INTEGER NOT NULL DEFAULT 1,
                title TEXT NOT NULL,
                detail TEXT NOT NULL DEFAULT '',
                read_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            INSERT INTO notifications_v045 (
                id, notif_uid, recipient_uid, project_id, project_uid, kind,
                resource_type, resource_uid, actor_uid, group_key, aggregate_count,
                title, detail, read_at_ms, created_at_ms, updated_at_ms
            )
            SELECT
                id, notif_uid, recipient_uid, project_id, project_uid, kind,
                resource_type, resource_uid, actor_uid, group_key, aggregate_count,
                title, detail, read_at_ms, created_at_ms, updated_at_ms
            FROM notifications;
            DROP TABLE notifications;
            ALTER TABLE notifications_v045 RENAME TO notifications;
            CREATE INDEX IF NOT EXISTS idx_notifications_recipient ON notifications(recipient_uid, read_at_ms, updated_at_ms DESC);
        ",
    },
    Migration {
        version: 46,
        name: "046_ai_pre_authorizations",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_pre_authorizations (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                preauth_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                subject_uid TEXT NOT NULL,
                subject_kind TEXT NOT NULL CHECK (subject_kind IN ('human', 'agent')),
                allowed_channels_json TEXT NOT NULL DEFAULT '[\"builtin_ai\"]',
                allowed_actions_json TEXT NOT NULL,
                scope_json TEXT NOT NULL DEFAULT '{}',
                max_per_run INTEGER NOT NULL CHECK (max_per_run >= 1),
                max_cumulative INTEGER NOT NULL CHECK (max_cumulative >= max_per_run),
                max_overwrite_count INTEGER,
                window_secs INTEGER NOT NULL DEFAULT 86400 CHECK (window_secs >= 60),
                allow_auto_complete INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'revoked', 'expired')),
                granted_by_uid TEXT NOT NULL,
                revoked_by_uid TEXT,
                revoke_reason TEXT NOT NULL DEFAULT '',
                expires_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                revoked_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_ai_preauth_lookup
                ON ai_pre_authorizations(project_id, subject_uid, status, expires_at_ms);

            CREATE TABLE IF NOT EXISTS ai_preauth_usage (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                preauth_uid TEXT NOT NULL REFERENCES ai_pre_authorizations(preauth_uid) ON DELETE CASCADE,
                run_key TEXT NOT NULL,
                window_bucket INTEGER NOT NULL,
                item_count INTEGER NOT NULL,
                overwrite_count INTEGER NOT NULL DEFAULT 0,
                recorded_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_preauth_usage_run
                ON ai_preauth_usage(preauth_uid, run_key);
            CREATE INDEX IF NOT EXISTS idx_ai_preauth_usage_window
                ON ai_preauth_usage(preauth_uid, window_bucket);

            CREATE TABLE IF NOT EXISTS ai_policy_adjudications (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                adjudication_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                subject_uid TEXT NOT NULL,
                channel TEXT NOT NULL,
                action_kind TEXT NOT NULL,
                run_key TEXT NOT NULL,
                decision TEXT NOT NULL CHECK (decision IN ('forbidden', 'per_action_manual_confirm', 'auto_commit_pre_authorized', 'default_preview')),
                reason_code TEXT NOT NULL,
                reason TEXT NOT NULL,
                preauth_uid TEXT,
                manual_approval_uid TEXT,
                verification_required INTEGER NOT NULL DEFAULT 0,
                item_count INTEGER NOT NULL,
                overwrite_count INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_policy_adjudications_project
                ON ai_policy_adjudications(project_id, created_at_ms DESC);
        ",
    },
    Migration {
        version: 47,
        name: "047_ai_execution_runs",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_runs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                plan_uid TEXT NOT NULL REFERENCES ai_change_plans(plan_uid) ON DELETE CASCADE,
                approval_uid TEXT,
                preauth_uid TEXT,
                batch_uid TEXT NOT NULL UNIQUE,
                channel TEXT NOT NULL,
                initiator_uid TEXT NOT NULL,
                initiator_kind TEXT NOT NULL,
                executor_uid TEXT NOT NULL,
                executor_kind TEXT NOT NULL,
                approver_uid TEXT,
                model_uid TEXT,
                model_id TEXT,
                tool_names_json TEXT NOT NULL DEFAULT '[]',
                input_versions_json TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL CHECK (status IN ('preparing', 'pending_confirmation', 'running', 'succeeded', 'partial_failed', 'failed', 'canceled', 'restored')),
                prompt_tokens INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                total_steps INTEGER NOT NULL DEFAULT 0,
                succeeded_steps INTEGER NOT NULL DEFAULT 0,
                failed_steps INTEGER NOT NULL DEFAULT 0,
                skipped_steps INTEGER NOT NULL DEFAULT 0,
                cancel_requested INTEGER NOT NULL DEFAULT 0,
                idempotency_key TEXT,
                error_summary TEXT NOT NULL DEFAULT '',
                recovery_report_json TEXT NOT NULL DEFAULT '{}',
                started_at_ms INTEGER,
                finished_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_ai_runs_idempotency
                ON ai_runs(project_id, idempotency_key) WHERE idempotency_key IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_ai_runs_project_time
                ON ai_runs(project_id, created_at_ms DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_ai_runs_plan
                ON ai_runs(plan_uid, created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS ai_run_steps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                step_uid TEXT NOT NULL UNIQUE,
                run_uid TEXT NOT NULL REFERENCES ai_runs(run_uid) ON DELETE CASCADE,
                plan_item_uid TEXT NOT NULL,
                seq_no INTEGER NOT NULL,
                resource_kind TEXT NOT NULL,
                resource_uid TEXT,
                action_kind TEXT NOT NULL,
                expected_version INTEGER,
                before_snapshot_json TEXT NOT NULL DEFAULT '{}',
                after_payload_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'succeeded', 'failed', 'canceled', 'restored', 'restore_conflict')),
                applied_version INTEGER,
                readback_verified INTEGER NOT NULL DEFAULT 0,
                readback_snapshot_json TEXT NOT NULL DEFAULT '{}',
                readback_error TEXT NOT NULL DEFAULT '',
                attempt_count INTEGER NOT NULL DEFAULT 0,
                error_code TEXT NOT NULL DEFAULT '',
                error_message TEXT NOT NULL DEFAULT '',
                started_at_ms INTEGER,
                finished_at_ms INTEGER,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_run_steps_run
                ON ai_run_steps(run_uid, seq_no ASC);
        ",
    },
    Migration {
        version: 48,
        name: "048_ai_project_planning",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_project_plans (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_plan_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT,
                initiator_uid TEXT NOT NULL,
                idempotency_key TEXT,
                prompt_text TEXT NOT NULL DEFAULT '',
                template_key TEXT NOT NULL DEFAULT 'software_dev',
                project_draft_json TEXT NOT NULL DEFAULT '{}',
                modules_draft_json TEXT NOT NULL DEFAULT '[]',
                lists_draft_json TEXT NOT NULL DEFAULT '[]',
                tasks_draft_json TEXT NOT NULL DEFAULT '[]',
                auth_scope_json TEXT NOT NULL DEFAULT '{}',
                created_project_uid TEXT,
                created_resources_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'preview' CHECK (status IN ('preview', 'partial_failed', 'committed', 'canceled')),
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (initiator_uid, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_project_plans_initiator
                ON ai_project_plans(initiator_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 49,
        name: "049_ai_doc_report_bindings",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_doc_report_bindings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                binding_uid TEXT NOT NULL UNIQUE,
                doc_uid TEXT NOT NULL,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                generated_at_ms INTEGER NOT NULL,
                criteria_text TEXT NOT NULL DEFAULT '',
                bound_sources_json TEXT NOT NULL DEFAULT '[]',
                unconfirmed_inferences_json TEXT NOT NULL DEFAULT '[]',
                computed_totals_json TEXT NOT NULL DEFAULT '{}',
                last_refreshed_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_doc_report_bindings_doc
                ON ai_doc_report_bindings(project_id, doc_uid, updated_at_ms DESC);
        ",
    },
    Migration {
        version: 50,
        name: "050_ai_table_blueprints",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_sample_records (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                sample_uid TEXT NOT NULL UNIQUE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                values_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_sample_records_table
                ON tbl_sample_records(table_id, id ASC);

            CREATE TABLE IF NOT EXISTS ai_table_blueprints (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                blueprint_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                initiator_uid TEXT NOT NULL,
                idempotency_key TEXT,
                prompt_text TEXT NOT NULL DEFAULT '',
                draft_schema_json TEXT NOT NULL DEFAULT '{}',
                conflicts_json TEXT NOT NULL DEFAULT '[]',
                formula_validations_json TEXT NOT NULL DEFAULT '[]',
                created_table_uids_json TEXT NOT NULL DEFAULT '[]',
                created_tables_json TEXT NOT NULL DEFAULT '[]',
                created_sample_count INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'preview' CHECK (status IN ('preview', 'committed', 'canceled')),
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (project_id, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_table_blueprints_project
                ON ai_table_blueprints(project_id, created_at_ms DESC);
        ",
    },
    Migration {
        version: 51,
        name: "051_ai_table_ops",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_record_field_origins (
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                field_uid TEXT NOT NULL,
                origin TEXT NOT NULL CHECK (origin IN ('manual', 'ai_batch', 'ai_autofill', 'import')),
                updated_by_uid TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY (record_id, field_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_record_field_origins_origin
                ON tbl_record_field_origins(record_id, origin);

            CREATE TABLE IF NOT EXISTS ai_table_batches (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                batch_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                table_uid TEXT NOT NULL,
                initiator_uid TEXT NOT NULL,
                scope TEXT NOT NULL CHECK (scope IN ('current_page', 'selected', 'all_filtered')),
                protect_manual_values INTEGER NOT NULL DEFAULT 1,
                field_patches_json TEXT NOT NULL DEFAULT '{}',
                idempotency_key TEXT,
                status TEXT NOT NULL DEFAULT 'preview' CHECK (status IN ('preview', 'succeeded', 'partial_failed', 'failed')),
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (project_id, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_table_batches_table
                ON ai_table_batches(project_id, table_id, created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS ai_table_batch_rows (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                row_uid TEXT NOT NULL UNIQUE,
                batch_uid TEXT NOT NULL REFERENCES ai_table_batches(batch_uid) ON DELETE CASCADE,
                seq_no INTEGER NOT NULL,
                record_id INTEGER NOT NULL,
                record_uid TEXT NOT NULL,
                expected_version INTEGER NOT NULL,
                applied_version INTEGER,
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'succeeded', 'failed', 'manual_protected')),
                patch_json TEXT NOT NULL DEFAULT '{}',
                protected_field_uids_json TEXT NOT NULL DEFAULT '[]',
                applied_field_uids_json TEXT NOT NULL DEFAULT '[]',
                attempt_count INTEGER NOT NULL DEFAULT 0,
                error_code TEXT NOT NULL DEFAULT '',
                error_message TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_table_batch_rows_batch
                ON ai_table_batch_rows(batch_uid, seq_no ASC);
        ",
    },
    Migration {
        version: 52,
        name: "052_ai_autofill_columns",
        sql: "
            CREATE TABLE IF NOT EXISTS tbl_ai_fill_configs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                config_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
                table_uid TEXT NOT NULL,
                field_uid TEXT NOT NULL,
                input_field_uids_json TEXT NOT NULL DEFAULT '[]',
                model_uid TEXT,
                model_id TEXT,
                prompt_template TEXT NOT NULL DEFAULT '',
                output_type TEXT NOT NULL DEFAULT 'text',
                output_constraints_json TEXT NOT NULL DEFAULT '{}',
                trigger_mode TEXT NOT NULL DEFAULT 'manual' CHECK (trigger_mode IN ('manual', 'on_create', 'on_input_change', 'scheduled')),
                overwrite_scope TEXT NOT NULL DEFAULT 'empty_only' CHECK (overwrite_scope IN ('empty_only', 'ai_only', 'all_with_confirm')),
                protect_manual_values INTEGER NOT NULL DEFAULT 1,
                daily_call_limit INTEGER NOT NULL DEFAULT 100 CHECK (daily_call_limit >= 0),
                monthly_call_limit INTEGER NOT NULL DEFAULT 3000 CHECK (monthly_call_limit >= 0),
                calls_used_today INTEGER NOT NULL DEFAULT 0,
                calls_used_month INTEGER NOT NULL DEFAULT 0,
                usage_day_key TEXT NOT NULL DEFAULT '',
                usage_month_key TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (table_id, field_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_ai_fill_configs_table
                ON tbl_ai_fill_configs(project_id, table_id, field_uid);

            CREATE TABLE IF NOT EXISTS tbl_ai_fill_cell_states (
                record_id INTEGER NOT NULL REFERENCES tbl_records(id) ON DELETE CASCADE,
                record_uid TEXT NOT NULL,
                field_uid TEXT NOT NULL,
                config_uid TEXT NOT NULL,
                last_input_hash TEXT NOT NULL DEFAULT '',
                last_input_version INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL CHECK (status IN ('succeeded', 'failed', 'skipped_manual', 'skipped_non_empty', 'skipped_dedup', 'blocked_quota')),
                model_uid TEXT,
                model_id TEXT,
                source_summary_json TEXT NOT NULL DEFAULT '{}',
                failure_reason TEXT NOT NULL DEFAULT '',
                trigger_source TEXT NOT NULL DEFAULT '',
                ran_at_ms INTEGER NOT NULL,
                PRIMARY KEY (record_id, field_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_tbl_ai_fill_states_config
                ON tbl_ai_fill_cell_states(config_uid, ran_at_ms DESC);
        ",
    },
    Migration {
        version: 53,
        name: "053_ai_workbook_plans",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_workbook_op_plans (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                op_plan_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                workbook_uid TEXT NOT NULL,
                initiator_uid TEXT NOT NULL,
                idempotency_key TEXT,
                title TEXT NOT NULL DEFAULT '',
                bound_version INTEGER NOT NULL,
                ops_json TEXT NOT NULL DEFAULT '[]',
                target_ranges_json TEXT NOT NULL DEFAULT '[]',
                diffs_json TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'preview' CHECK (status IN ('preview', 'committed', 'canceled')),
                applied_version INTEGER,
                recalc_job_id TEXT,
                readback_verified INTEGER NOT NULL DEFAULT 0,
                readback_cells_json TEXT NOT NULL DEFAULT '[]',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (project_id, workbook_uid, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_wb_op_plans_wb
                ON ai_workbook_op_plans(project_id, workbook_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 54,
        name: "054_ai_insights",
        sql: "
            CREATE TABLE IF NOT EXISTS ai_project_summaries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                summary_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN ('home_summary', 'weekly_report', 'risk_analysis')),
                generated_at_ms INTEGER NOT NULL,
                criteria_json TEXT NOT NULL DEFAULT '{}',
                filter_scope_json TEXT NOT NULL DEFAULT '{}',
                source_versions_json TEXT NOT NULL DEFAULT '[]',
                omissions_json TEXT NOT NULL DEFAULT '[]',
                unconfirmed_inferences_json TEXT NOT NULL DEFAULT '[]',
                stale_recalculating INTEGER NOT NULL DEFAULT 0 CHECK (stale_recalculating IN (0, 1)),
                partial_failure_notice TEXT NOT NULL DEFAULT '',
                content_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ai_project_summaries_proj_kind
                ON ai_project_summaries(project_id, kind, generated_at_ms DESC, id DESC);

            CREATE TABLE IF NOT EXISTS ai_full_workspace_plans (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workspace_plan_uid TEXT NOT NULL UNIQUE,
                plan_uid TEXT,
                initiator_uid TEXT NOT NULL,
                idempotency_key TEXT,
                prompt_text TEXT NOT NULL,
                template_key TEXT NOT NULL,
                locale TEXT NOT NULL DEFAULT 'zh-CN',
                project_draft_json TEXT NOT NULL,
                modules_draft_json TEXT NOT NULL DEFAULT '[]',
                lists_draft_json TEXT NOT NULL DEFAULT '[]',
                tasks_draft_json TEXT NOT NULL DEFAULT '[]',
                docs_draft_json TEXT NOT NULL DEFAULT '[]',
                tables_draft_json TEXT NOT NULL DEFAULT '[]',
                workbooks_draft_json TEXT NOT NULL DEFAULT '[]',
                auth_scope_json TEXT NOT NULL DEFAULT '{}',
                created_project_uid TEXT,
                created_resources_json TEXT NOT NULL DEFAULT '{}',
                cross_links_json TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'preview' CHECK (status IN ('preview', 'partial_failed', 'committed', 'canceled')),
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (initiator_uid, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_ai_full_workspace_plans_init
                ON ai_full_workspace_plans(initiator_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 55,
        name: "055_external_rest_and_agent_caps",
        sql: "
            ALTER TABLE agent_tokens ADD COLUMN last_used_at_ms INTEGER;
            ALTER TABLE agents ADD COLUMN can_create_project INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE agents ADD COLUMN locale TEXT NOT NULL DEFAULT 'zh-CN';

            CREATE TABLE IF NOT EXISTS ext_result_refs (
                ref_uid TEXT PRIMARY KEY,
                agent_uid TEXT NOT NULL,
                project_uid TEXT NOT NULL,
                content_type TEXT NOT NULL DEFAULT 'application/json',
                payload_json TEXT NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ext_result_refs_exp
                ON ext_result_refs(expires_at_ms);
            CREATE INDEX IF NOT EXISTS idx_ext_result_refs_agent
                ON ext_result_refs(agent_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 56,
        name: "056_ext_project_creation_requests",
        sql: "
            CREATE TABLE IF NOT EXISTS ext_project_creation_requests (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                request_uid TEXT NOT NULL UNIQUE,
                agent_id INTEGER NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
                agent_uid TEXT NOT NULL,
                channel TEXT NOT NULL CHECK (channel IN ('rest', 'mcp')),
                idempotency_key TEXT,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                icon TEXT NOT NULL DEFAULT 'folder',
                color TEXT NOT NULL DEFAULT '#2563eb',
                timezone TEXT NOT NULL DEFAULT 'UTC',
                owner_user_uid TEXT NOT NULL,
                requested_agent_access INTEGER NOT NULL DEFAULT 0 CHECK (requested_agent_access IN (0, 1)),
                requested_agent_role TEXT NOT NULL DEFAULT 'editor',
                requested_agent_actions_json TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'pending_human_confirmation'
                    CHECK (status IN ('pending_human_confirmation', 'approved', 'rejected')),
                decided_by_user_uid TEXT,
                decided_note TEXT NOT NULL DEFAULT '',
                granted_agent_access INTEGER NOT NULL DEFAULT 0 CHECK (granted_agent_access IN (0, 1)),
                granted_agent_role TEXT,
                granted_agent_actions_json TEXT NOT NULL DEFAULT '[]',
                created_project_uid TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                decided_at_ms INTEGER,
                UNIQUE (agent_uid, idempotency_key)
            );
            CREATE INDEX IF NOT EXISTS idx_ext_proj_req_owner
                ON ext_project_creation_requests(owner_user_uid, status, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_ext_proj_req_agent
                ON ext_project_creation_requests(agent_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 57,
        name: "057_mcp_oauth21",
        sql: "
            CREATE TABLE IF NOT EXISTS oauth_clients (
                client_id TEXT PRIMARY KEY,
                client_name TEXT NOT NULL,
                registration_kind TEXT NOT NULL CHECK (registration_kind IN ('pre_registered', 'cimd', 'dynamic')),
                redirect_uris_json TEXT NOT NULL,
                allowed_scopes_json TEXT NOT NULL DEFAULT '[]',
                linked_agent_uid TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_oauth_clients_agent
                ON oauth_clients(linked_agent_uid, status);

            CREATE TABLE IF NOT EXISTS oauth_auth_codes (
                code_hash TEXT PRIMARY KEY,
                client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
                user_uid TEXT NOT NULL,
                agent_uid TEXT NOT NULL,
                redirect_uri TEXT NOT NULL,
                resource_audience TEXT NOT NULL,
                scopes_json TEXT NOT NULL,
                project_uids_json TEXT NOT NULL,
                code_challenge TEXT NOT NULL,
                code_challenge_method TEXT NOT NULL CHECK (code_challenge_method = 'S256'),
                expires_at_ms INTEGER NOT NULL,
                consumed_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS oauth_delegations (
                delegation_uid TEXT PRIMARY KEY,
                client_id TEXT NOT NULL REFERENCES oauth_clients(client_id) ON DELETE CASCADE,
                identity_mode TEXT NOT NULL CHECK (identity_mode IN ('user_delegated', 'independent_service')),
                delegator_user_uid TEXT,
                agent_uid TEXT NOT NULL,
                resource_audience TEXT NOT NULL,
                scopes_json TEXT NOT NULL,
                project_uids_json TEXT NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                revoked_at_ms INTEGER,
                revoke_reason TEXT NOT NULL DEFAULT '',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_oauth_delegations_user
                ON oauth_delegations(delegator_user_uid, revoked_at_ms, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_oauth_delegations_agent
                ON oauth_delegations(agent_uid, revoked_at_ms);

            CREATE TABLE IF NOT EXISTS oauth_tokens (
                token_uid TEXT PRIMARY KEY,
                delegation_uid TEXT NOT NULL REFERENCES oauth_delegations(delegation_uid) ON DELETE CASCADE,
                token_kind TEXT NOT NULL CHECK (token_kind IN ('access', 'refresh')),
                token_hash TEXT NOT NULL UNIQUE,
                family_uid TEXT NOT NULL,
                rotated_to_token_uid TEXT,
                resource_audience TEXT NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                revoked_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_oauth_tokens_family
                ON oauth_tokens(family_uid, token_kind, revoked_at_ms);
            CREATE INDEX IF NOT EXISTS idx_oauth_tokens_delegation
                ON oauth_tokens(delegation_uid, revoked_at_ms);
        ",
    },
    Migration {
        version: 58,
        name: "058_agent_management_and_member_policy",
        sql: "
            ALTER TABLE agents ADD COLUMN avatar_color TEXT NOT NULL DEFAULT '#2563eb';
            ALTER TABLE agents ADD COLUMN avatar_initials TEXT NOT NULL DEFAULT 'AG';
            ALTER TABLE agents ADD COLUMN default_ttl_days INTEGER NOT NULL DEFAULT 90;
            ALTER TABLE agents ADD COLUMN approval_policy TEXT NOT NULL DEFAULT 'preview';
            ALTER TABLE agents ADD COLUMN quota_rpm INTEGER NOT NULL DEFAULT 60;
            ALTER TABLE agents ADD COLUMN quota_daily_calls INTEGER NOT NULL DEFAULT 10000;
            ALTER TABLE agents ADD COLUMN last_used_at_ms INTEGER;

            ALTER TABLE agent_tokens ADD COLUMN label TEXT NOT NULL DEFAULT 'default';
            ALTER TABLE agent_tokens ADD COLUMN token_prefix TEXT NOT NULL DEFAULT '';
            ALTER TABLE agent_tokens ADD COLUMN rotated_from_token_uid TEXT;
            ALTER TABLE agent_tokens ADD COLUMN revoke_reason TEXT NOT NULL DEFAULT '';

            CREATE TABLE IF NOT EXISTS agent_member_policies (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                policy_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                agent_uid TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                allowed_user_uids_json TEXT NOT NULL DEFAULT '[]',
                allowed_roles_json TEXT NOT NULL DEFAULT '[\"editor\",\"viewer\"]',
                max_members_per_run INTEGER NOT NULL DEFAULT 5,
                max_total_managed INTEGER NOT NULL DEFAULT 20,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                UNIQUE (project_id, agent_uid)
            );
            CREATE INDEX IF NOT EXISTS idx_agent_member_policies_proj
                ON agent_member_policies(project_uid, agent_uid);

            CREATE TABLE IF NOT EXISTS agent_member_change_requests (
                request_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                agent_uid TEXT NOT NULL,
                channel TEXT NOT NULL CHECK (channel IN ('web', 'rest', 'mcp')),
                action TEXT NOT NULL CHECK (action IN ('add_member', 'remove_member')),
                target_user_uid TEXT NOT NULL,
                target_role TEXT NOT NULL,
                reason TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'pending_confirmation'
                    CHECK (status IN ('pending_confirmation', 'approved', 'rejected')),
                decided_by_uid TEXT,
                decided_note TEXT NOT NULL DEFAULT '',
                decided_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_agent_member_chg_proj
                ON agent_member_change_requests(project_uid, status, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_agent_member_chg_agent
                ON agent_member_change_requests(agent_uid, created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS agent_call_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                call_uid TEXT NOT NULL UNIQUE,
                agent_uid TEXT NOT NULL,
                token_uid TEXT,
                channel TEXT NOT NULL CHECK (channel IN ('rest', 'mcp', 'oauth_mcp', 'web')),
                operation TEXT NOT NULL,
                project_uid TEXT,
                outcome TEXT NOT NULL CHECK (outcome IN ('allowed', 'denied', 'error')),
                status_code INTEGER NOT NULL,
                request_id TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_agent_call_logs_agent
                ON agent_call_logs(agent_uid, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_agent_call_logs_recent
                ON agent_call_logs(created_at_ms DESC);
        ",
    },
    Migration {
        version: 59,
        name: "059_agent_task_dispatch",
        sql: "
            CREATE TABLE IF NOT EXISTS agent_task_dispatches (
                dispatch_uid TEXT PRIMARY KEY,
                task_id INTEGER NOT NULL UNIQUE REFERENCES tasks(id) ON DELETE CASCADE,
                task_uid TEXT NOT NULL UNIQUE,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                agent_uid TEXT NOT NULL,
                assigner_user_uid TEXT NOT NULL,
                goal TEXT NOT NULL,
                due_at_ms INTEGER,
                allowed_resources_json TEXT NOT NULL DEFAULT '[]',
                required_categories_json TEXT NOT NULL DEFAULT '[\"tasks\"]',
                delivery_requirements TEXT NOT NULL DEFAULT '',
                dedupe_key TEXT,
                execution_state TEXT NOT NULL DEFAULT 'waiting_pickup'
                    CHECK (execution_state IN (
                        'waiting_pickup', 'claimed', 'running', 'waiting_approval',
                        'pending_review', 'completed', 'blocked', 'cancelled', 'reassigned'
                    )),
                lease_generation INTEGER NOT NULL DEFAULT 0,
                lease_token_hash TEXT,
                lease_channel TEXT,
                lease_holder_id TEXT,
                lease_claimed_at_ms INTEGER,
                lease_expires_at_ms INTEGER,
                remind_count INTEGER NOT NULL DEFAULT 0,
                last_reminded_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_agent_dispatch_agent_state
                ON agent_task_dispatches(agent_uid, execution_state, updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_agent_dispatch_proj_dedupe
                ON agent_task_dispatches(project_uid, dedupe_key);
            CREATE INDEX IF NOT EXISTS idx_agent_dispatch_exp
                ON agent_task_dispatches(execution_state, lease_expires_at_ms);
        ",
    },
    Migration {
        version: 60,
        name: "060_agent_dispatch_lifecycle",
        sql: "
            ALTER TABLE agent_task_dispatches ADD COLUMN progress_percent INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE agent_task_dispatches ADD COLUMN last_progress_summary TEXT NOT NULL DEFAULT '';
            ALTER TABLE agent_task_dispatches ADD COLUMN last_progress_at_ms INTEGER;
            ALTER TABLE agent_task_dispatches ADD COLUMN blocked_reason TEXT NOT NULL DEFAULT '';
            ALTER TABLE agent_task_dispatches ADD COLUMN blocked_next_step TEXT NOT NULL DEFAULT '';
            ALTER TABLE agent_task_dispatches ADD COLUMN failure_code TEXT NOT NULL DEFAULT '';
            ALTER TABLE agent_task_dispatches ADD COLUMN pending_approval_uid TEXT;
            ALTER TABLE agent_task_dispatches ADD COLUMN approval_paused_at_ms INTEGER;
        ",
    },
    Migration {
        version: 61,
        name: "061_agent_task_deliveries",
        sql: "
            ALTER TABLE agent_task_dispatches ADD COLUMN allow_auto_complete INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE agent_task_dispatches ADD COLUMN latest_delivery_uid TEXT;
            CREATE TABLE IF NOT EXISTS agent_task_deliveries (
                delivery_uid TEXT PRIMARY KEY,
                dispatch_uid TEXT NOT NULL REFERENCES agent_task_dispatches(dispatch_uid) ON DELETE CASCADE,
                task_uid TEXT NOT NULL,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                agent_uid TEXT NOT NULL,
                revision_no INTEGER NOT NULL,
                channel TEXT NOT NULL CHECK (channel IN ('rest', 'mcp', 'web')),
                deliverable_links_json TEXT NOT NULL DEFAULT '[]',
                change_summary TEXT NOT NULL,
                verification_passed INTEGER NOT NULL DEFAULT 0,
                verification_report_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'pending_review'
                    CHECK (status IN ('pending_review', 'approved', 'returned', 'auto_completed')),
                effective_reviewer_uid TEXT,
                reviewer_takeover INTEGER NOT NULL DEFAULT 0,
                decided_by_uid TEXT,
                review_feedback TEXT NOT NULL DEFAULT '',
                reviewed_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (dispatch_uid, revision_no)
            );
            CREATE INDEX IF NOT EXISTS idx_agent_deliveries_proj_status
                ON agent_task_deliveries(project_uid, status, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_agent_deliveries_task
                ON agent_task_deliveries(task_uid, revision_no DESC);
        ",
    },
    Migration {
        version: 62,
        name: "062_webhooks_and_inbound_events",
        sql: "
            CREATE TABLE IF NOT EXISTS webhook_subscriptions (
                webhook_uid TEXT PRIMARY KEY,
                project_uid TEXT,
                name TEXT NOT NULL,
                target_url TEXT NOT NULL,
                allow_approved_private INTEGER NOT NULL DEFAULT 0,
                subscribed_events_json TEXT NOT NULL DEFAULT '[]',
                signing_secret_uid TEXT NOT NULL,
                secret_fingerprint TEXT NOT NULL,
                secret_prefix TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                timeout_ms INTEGER NOT NULL DEFAULT 5000,
                max_retries INTEGER NOT NULL DEFAULT 3,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS webhook_deliveries (
                delivery_uid TEXT PRIMARY KEY,
                webhook_uid TEXT NOT NULL REFERENCES webhook_subscriptions(webhook_uid) ON DELETE CASCADE,
                event_id TEXT NOT NULL,
                event_type TEXT NOT NULL,
                project_uid TEXT,
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending'
                    CHECK (status IN ('pending', 'delivered', 'failed', 'dead_letter')),
                attempt_count INTEGER NOT NULL DEFAULT 0,
                max_attempts INTEGER NOT NULL DEFAULT 3,
                next_retry_at_ms INTEGER,
                last_http_status INTEGER,
                last_error TEXT NOT NULL DEFAULT '',
                last_attempt_at_ms INTEGER,
                delivered_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                UNIQUE (webhook_uid, event_id)
            );
            CREATE TABLE IF NOT EXISTS inbound_webhook_sources (
                source_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                name TEXT NOT NULL,
                signing_secret_uid TEXT NOT NULL,
                secret_fingerprint TEXT NOT NULL,
                secret_prefix TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                allowed_event_types_json TEXT NOT NULL DEFAULT '[\"*\"]',
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS inbound_webhook_events (
                inbound_event_uid TEXT PRIMARY KEY,
                source_uid TEXT NOT NULL REFERENCES inbound_webhook_sources(source_uid) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                external_event_id TEXT NOT NULL,
                event_type TEXT NOT NULL,
                event_timestamp_secs INTEGER NOT NULL,
                payload_sha256 TEXT NOT NULL,
                payload_summary_json TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'registered'
                    CHECK (status IN ('registered', 'consumed', 'ignored')),
                received_at_ms INTEGER NOT NULL,
                UNIQUE (source_uid, external_event_id)
            );
            CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_retry
                ON webhook_deliveries(status, next_retry_at_ms);
            CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_sub
                ON webhook_deliveries(webhook_uid, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_inbound_webhook_events_proj
                ON inbound_webhook_events(project_uid, received_at_ms DESC);
        ",
    },
    Migration {
        version: 63,
        name: "063_automation_rules_and_runs",
        sql: "
            CREATE TABLE IF NOT EXISTS automation_rules (
                rule_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                template_key TEXT,
                enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
                paused_by_archive INTEGER NOT NULL DEFAULT 0,
                trigger_type TEXT NOT NULL CHECK (trigger_type IN (
                    'schedule', 'task_changed', 'record_created', 'record_updated',
                    'file_uploaded', 'due_soon', 'overdue', 'webhook_inbound'
                )),
                schedule_spec_json TEXT NOT NULL DEFAULT '{}',
                timezone TEXT NOT NULL DEFAULT 'UTC',
                filter_json TEXT NOT NULL DEFAULT '{}',
                action_type TEXT NOT NULL CHECK (action_type IN (
                    'create_task', 'notify', 'generate_report', 'run_autofill',
                    'dispatch_webhook', 'update_record'
                )),
                action_config_json TEXT NOT NULL DEFAULT '{}',
                executor_kind TEXT NOT NULL DEFAULT 'human' CHECK (executor_kind IN ('human', 'agent')),
                executor_uid TEXT NOT NULL,
                approval_threshold TEXT NOT NULL DEFAULT 'always_preview' CHECK (approval_threshold IN (
                    'always_preview', 'preauth_low_risk', 'manual_required'
                )),
                preauth_uid TEXT,
                max_runs_per_day INTEGER NOT NULL DEFAULT 100,
                max_trigger_depth INTEGER NOT NULL DEFAULT 3,
                notify_on_failure_uid TEXT,
                next_run_at_ms INTEGER,
                last_run_at_ms INTEGER,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS automation_runs (
                run_uid TEXT PRIMARY KEY,
                rule_uid TEXT NOT NULL REFERENCES automation_rules(rule_uid) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                trigger_mode TEXT NOT NULL CHECK (trigger_mode IN (
                    'schedule', 'event', 'manual_backfill', 'dry_run'
                )),
                trigger_source TEXT NOT NULL DEFAULT '',
                trigger_depth INTEGER NOT NULL DEFAULT 0,
                cycle_key TEXT NOT NULL,
                target_key TEXT NOT NULL,
                dedupe_key TEXT NOT NULL,
                is_dry_run INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL CHECK (status IN (
                    'simulated', 'succeeded', 'skipped_duplicate', 'skipped_loop',
                    'skipped_disabled', 'pending_approval', 'denied_revoked',
                    'quota_exceeded', 'failed'
                )),
                effect_summary TEXT NOT NULL DEFAULT '',
                created_resource_uid TEXT,
                error_message TEXT NOT NULL DEFAULT '',
                started_at_ms INTEGER NOT NULL,
                finished_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS automation_dedupe_keys (
                rule_uid TEXT NOT NULL REFERENCES automation_rules(rule_uid) ON DELETE CASCADE,
                cycle_key TEXT NOT NULL,
                target_key TEXT NOT NULL,
                run_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (rule_uid, cycle_key, target_key)
            );
            CREATE INDEX IF NOT EXISTS idx_automation_rules_proj_enabled
                ON automation_rules(project_uid, enabled);
            CREATE INDEX IF NOT EXISTS idx_automation_runs_rule_started
                ON automation_runs(rule_uid, started_at_ms DESC);

            CREATE TABLE notifications_v063 (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                notif_uid TEXT NOT NULL UNIQUE,
                recipient_uid TEXT NOT NULL,
                project_id INTEGER REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT,
                kind TEXT NOT NULL CHECK (kind IN (
                    'assign', 'mention', 'reply', 'takeover', 'cancel', 'due_reminder',
                    'ai_pending_approval', 'ai_approval_decided',
                    'automation_failed', 'automation_notify'
                )),
                resource_type TEXT NOT NULL,
                resource_uid TEXT NOT NULL,
                actor_uid TEXT NOT NULL,
                group_key TEXT NOT NULL,
                aggregate_count INTEGER NOT NULL DEFAULT 1,
                title TEXT NOT NULL,
                detail TEXT NOT NULL DEFAULT '',
                read_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            INSERT INTO notifications_v063 (
                id, notif_uid, recipient_uid, project_id, project_uid, kind,
                resource_type, resource_uid, actor_uid, group_key, aggregate_count,
                title, detail, read_at_ms, created_at_ms, updated_at_ms
            )
            SELECT
                id, notif_uid, recipient_uid, project_id, project_uid, kind,
                resource_type, resource_uid, actor_uid, group_key, aggregate_count,
                title, detail, read_at_ms, created_at_ms, updated_at_ms
            FROM notifications;
            DROP TABLE notifications;
            ALTER TABLE notifications_v063 RENAME TO notifications;
            CREATE INDEX IF NOT EXISTS idx_notifications_recipient
                ON notifications(recipient_uid, read_at_ms, updated_at_ms DESC);
        ",
    },
    Migration {
        version: 64,
        name: "064_service_identity_reconfirm_and_workspace_settings",
        sql: "
            ALTER TABLE agents ADD COLUMN needs_owner_reconfirmation INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE agents ADD COLUMN reconfirmed_by_uid TEXT;
            ALTER TABLE agents ADD COLUMN reconfirmed_at_ms INTEGER;

            CREATE TABLE IF NOT EXISTS workspace_settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                workspace_name TEXT NOT NULL DEFAULT 'Nookrel',
                default_locale TEXT NOT NULL DEFAULT 'zh-CN',
                default_timezone TEXT NOT NULL DEFAULT 'UTC',
                updated_by_uid TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO workspace_settings (
                id, workspace_name, default_locale, default_timezone, updated_by_uid, updated_at_ms
            ) VALUES (1, 'Nookrel', 'zh-CN', 'UTC', 'system', 0);
        ",
    },
    Migration {
        version: 65,
        name: "065_project_exports_and_import_batches",
        sql: "
            CREATE TABLE IF NOT EXISTS project_export_packages (
                export_uid TEXT PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                project_uid TEXT NOT NULL,
                project_name TEXT NOT NULL,
                created_by_uid TEXT NOT NULL,
                format_version TEXT NOT NULL DEFAULT 'nookrel-project-export/1',
                manifest_sha256 TEXT NOT NULL,
                package_sha256 TEXT NOT NULL,
                package_size_bytes INTEGER NOT NULL,
                object_counts_json TEXT NOT NULL,
                excluded_categories_json TEXT NOT NULL,
                missing_items_json TEXT NOT NULL DEFAULT '[]',
                package_path TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_project_export_packages_proj
                ON project_export_packages(project_uid, created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS project_import_batches (
                import_uid TEXT PRIMARY KEY,
                source_export_uid TEXT NOT NULL,
                target_project_uid TEXT NOT NULL,
                imported_by_uid TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending_permission_confirm','completed')),
                proposed_permission_map_json TEXT NOT NULL,
                confirmed_permission_map_json TEXT,
                counts_json TEXT NOT NULL,
                missing_items_json TEXT NOT NULL DEFAULT '[]',
                created_at_ms INTEGER NOT NULL,
                confirmed_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_project_import_batches_proj
                ON project_import_batches(target_project_uid, created_at_ms DESC);
        ",
    },
    Migration {
        version: 66,
        name: "066_online_backup_chain_and_pins",
        sql: "
            CREATE TABLE IF NOT EXISTS backup_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                backup_dir TEXT NOT NULL DEFAULT '',
                replication_target_dir TEXT NOT NULL DEFAULT '',
                offline_export_dir TEXT NOT NULL DEFAULT '',
                retention_days INTEGER NOT NULL DEFAULT 30,
                full_interval_hours INTEGER NOT NULL DEFAULT 24,
                incremental_interval_mins INTEGER NOT NULL DEFAULT 30,
                require_replication INTEGER NOT NULL DEFAULT 0,
                updated_by_uid TEXT NOT NULL DEFAULT 'system',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO backup_config (
                id, backup_dir, replication_target_dir, offline_export_dir,
                retention_days, full_interval_hours, incremental_interval_mins,
                require_replication, updated_by_uid, updated_at_ms
            ) VALUES (1, '', '', '', 30, 24, 30, 0, 'system', 0);

            CREATE TABLE IF NOT EXISTS backup_recovery_points (
                backup_id TEXT PRIMARY KEY,
                kind TEXT NOT NULL CHECK (kind IN ('full', 'incremental')),
                status TEXT NOT NULL CHECK (status IN ('running', 'published', 'failed', 'pruned')),
                baseline_id TEXT NOT NULL,
                parent_id TEXT,
                format_version TEXT NOT NULL,
                key_version INTEGER NOT NULL,
                commit_seq INTEGER NOT NULL DEFAULT 0,
                db_data_version INTEGER NOT NULL DEFAULT 0,
                sqlite_version TEXT NOT NULL DEFAULT '',
                auth_generation INTEGER NOT NULL DEFAULT 1,
                object_count INTEGER NOT NULL DEFAULT 0,
                changed_block_count INTEGER NOT NULL DEFAULT 0,
                tombstone_count INTEGER NOT NULL DEFAULT 0,
                compressed_bytes INTEGER NOT NULL DEFAULT 0,
                manifest_sha256 TEXT NOT NULL DEFAULT '',
                replication_target TEXT NOT NULL DEFAULT '',
                replication_verified INTEGER NOT NULL DEFAULT 0,
                missing_objects_json TEXT NOT NULL DEFAULT '[]',
                error_message TEXT NOT NULL DEFAULT '',
                local_path TEXT NOT NULL DEFAULT '',
                created_by_uid TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                finished_at_ms INTEGER,
                expires_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_backup_points_status_time
                ON backup_recovery_points(status, started_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_backup_points_baseline
                ON backup_recovery_points(baseline_id, status);

            CREATE TABLE IF NOT EXISTS backup_object_pins (
                pin_uid TEXT PRIMARY KEY,
                backup_id TEXT NOT NULL,
                object_kind TEXT NOT NULL,
                object_key TEXT NOT NULL,
                rel_path TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_backup_pins_backup ON backup_object_pins(backup_id);
            CREATE INDEX IF NOT EXISTS idx_backup_pins_key ON backup_object_pins(object_key);

            CREATE TABLE IF NOT EXISTS backup_offline_exports (
                export_id TEXT PRIMARY KEY,
                backup_id TEXT NOT NULL,
                baseline_id TEXT NOT NULL,
                format_version TEXT NOT NULL,
                key_version INTEGER NOT NULL,
                archive_path TEXT NOT NULL,
                manifest_path TEXT NOT NULL,
                archive_sha256 TEXT NOT NULL,
                manifest_sha256 TEXT NOT NULL,
                archive_size_bytes INTEGER NOT NULL,
                object_count INTEGER NOT NULL,
                created_by_uid TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_backup_offline_exports_backup
                ON backup_offline_exports(backup_id, created_at_ms DESC);
        ",
    },
    Migration {
        version: 67,
        name: "067_site_restore_and_quarantine",
        sql: "
            CREATE TABLE IF NOT EXISTS site_restore_runs (
                restore_id TEXT PRIMARY KEY,
                mode TEXT NOT NULL CHECK (mode IN ('drill', 'execute')),
                status TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
                backup_id TEXT NOT NULL,
                baseline_id TEXT NOT NULL,
                pre_restore_backup_id TEXT,
                previous_auth_generation INTEGER NOT NULL DEFAULT 1,
                new_auth_generation INTEGER NOT NULL DEFAULT 1,
                audit_preserved_count INTEGER NOT NULL DEFAULT 0,
                fts_rebuilt INTEGER NOT NULL DEFAULT 0,
                summary_json TEXT NOT NULL DEFAULT '{}',
                created_by_uid TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                finished_at_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_site_restore_runs_time
                ON site_restore_runs(started_at_ms DESC);

            CREATE TABLE IF NOT EXISTS site_restore_quarantine (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                quarantine_active INTEGER NOT NULL DEFAULT 0,
                owner_recovered INTEGER NOT NULL DEFAULT 1,
                latest_restore_id TEXT,
                backup_id TEXT,
                pre_restore_backup_id TEXT,
                owner_user_id INTEGER,
                owner_recovery_code_hash TEXT,
                owner_recovery_used INTEGER NOT NULL DEFAULT 0,
                auth_generation INTEGER NOT NULL DEFAULT 1,
                fts_rebuilt INTEGER NOT NULL DEFAULT 0,
                disabled_accounts_json TEXT NOT NULL DEFAULT '[]',
                paused_models_json TEXT NOT NULL DEFAULT '[]',
                paused_webhooks_json TEXT NOT NULL DEFAULT '[]',
                paused_automations_json TEXT NOT NULL DEFAULT '[]',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO site_restore_quarantine (
                id, quarantine_active, owner_recovered, auth_generation, fts_rebuilt, updated_at_ms
            ) VALUES (1, 0, 1, 1, 0, 0);

            CREATE TABLE IF NOT EXISTS site_restore_account_checks (
                restore_id TEXT NOT NULL,
                user_id INTEGER NOT NULL,
                user_uid TEXT NOT NULL,
                username TEXT NOT NULL,
                reason TEXT NOT NULL,
                verified_at_ms INTEGER,
                verified_by_uid TEXT,
                PRIMARY KEY (restore_id, user_id)
            );
        ",
    },
    Migration {
        version: 68,
        name: "068_scale_100k_indexes",
        sql: "
            CREATE INDEX IF NOT EXISTS idx_tbl_records_updated
                ON tbl_records(updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_tbl_records_deleted
                ON tbl_records(deleted_at_ms)
                WHERE deleted_at_ms IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_tasks_updated
                ON tasks(updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_docs_updated
                ON doc_documents(updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_comments_updated
                ON comments(updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_files_updated
                ON files(updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_workbooks_updated
                ON wb_workbooks(updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_tbl_typed_rec_field
                ON tbl_typed_indexes(table_id, record_id, field_id);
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
type BusyWaitObserver = Arc<dyn Fn(u64) + Send + Sync + 'static>;

fn tuned_pool_cache_size_kb() -> i64 {
    std::env::var("NOOKREL_SQLITE_CACHE_KB")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .map(|kb| -(kb.unsigned_abs().clamp(2048, 32768) as i64))
        .unwrap_or(-4096)
}

fn maybe_create_pre_migration_backup(
    conn: &Connection,
    db_path: &Path,
    migrations: &[Migration],
) -> Result<Option<PathBuf>, DbError> {
    let has_table: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if has_table.is_none() {
        return Ok(None);
    }
    let (applied_count, cur_max_ver): (i64, i64) = conn.query_row(
        "SELECT COUNT(1), COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if applied_count <= 0 {
        return Ok(None);
    }
    let mut has_pending = false;
    let mut target_ver = cur_max_ver as u32;
    for m in migrations {
        target_ver = target_ver.max(m.version);
        let exists: i64 = conn.query_row(
            "SELECT COUNT(1) FROM schema_migrations WHERE version = ?1",
            [m.version],
            |r| r.get(0),
        )?;
        if exists == 0 {
            has_pending = true;
        }
    }
    if !has_pending {
        return Ok(None);
    }

    let file_stem = db_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("nookrel.db");
    let snap_dir = db_path
        .parent()
        .map(|p| p.join(".pre_migration_snapshots"))
        .unwrap_or_else(|| std::env::temp_dir().join("nookrel-pre-migrate"));
    let _ = std::fs::create_dir_all(&snap_dir);
    let ts_sec = OffsetDateTime::now_utc().unix_timestamp();
    let snap_path = snap_dir.join(format!(
        "{file_stem}.pre-v{cur_max_ver}-to-v{target_ver}-{ts_sec}.bak"
    ));

    let mut dst = Connection::open(&snap_path)?;
    {
        let backup = Backup::new(conn, &mut dst)?;
        backup.run_to_completion(256, Duration::ZERO, None)?;
    }
    drop(dst);

    // Keep at most the 2 newest pre-migration snapshots so repeated upgrades stay bounded.
    if let Ok(entries) = std::fs::read_dir(&snap_dir) {
        let mut snaps: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let m = e.metadata().ok()?;
                if m.is_file() {
                    Some((m.modified().unwrap_or(std::time::UNIX_EPOCH), p))
                } else {
                    None
                }
            })
            .collect();
        if snaps.len() > 2 {
            snaps.sort_by_key(|(t, _)| *t);
            let remove_n = snaps.len() - 2;
            for (_, old_p) in snaps.into_iter().take(remove_n) {
                let _ = std::fs::remove_file(old_p);
            }
        }
    }

    Ok(Some(snap_path))
}

/// Dedicated single-writer thread + bounded reader pool (PRD 13.3 & 13.4).
pub struct DbPool {
    db_path: PathBuf,
    writer_tx: Option<mpsc::Sender<DbTask>>,
    reader_txs: Vec<mpsc::Sender<DbTask>>,
    next_reader: AtomicUsize,
    writer_active: Arc<std::sync::atomic::AtomicBool>,
    busy_wait_observer: Arc<std::sync::RwLock<Option<BusyWaitObserver>>>,
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl Drop for DbPool {
    fn drop(&mut self) {
        self.writer_tx.take();
        self.reader_txs.clear();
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

        // Open, take automatic pre-migration snapshot if upgrading an existing DB, and migrate synchronously.
        let mut writer_conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure_connection(&writer_conn, false)?;
        let pool_cache_kb = tuned_pool_cache_size_kb();
        writer_conn.pragma_update(None, "cache_size", pool_cache_kb)?;
        let _ = maybe_create_pre_migration_backup(&writer_conn, db_path, MIGRATIONS)?;
        run_migrations(&mut writer_conn, MIGRATIONS, None)?;

        let (writer_tx, mut writer_rx) = mpsc::channel::<DbTask>(queue_bound);
        let mut reader_txs = Vec::with_capacity(read_threads);
        let mut handles = Vec::with_capacity(1 + read_threads);
        let writer_active = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let busy_wait_observer: Arc<std::sync::RwLock<Option<BusyWaitObserver>>> =
            Arc::new(std::sync::RwLock::new(None));

        let writer_active_w = Arc::clone(&writer_active);
        let w_handle = thread::Builder::new()
            .name("nookrel-db-writer".to_owned())
            .spawn(move || {
                while let Some(task) = writer_rx.blocking_recv() {
                    writer_active_w.store(true, Ordering::Release);
                    task(&mut writer_conn);
                    writer_active_w.store(false, Ordering::Release);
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
            r_conn.pragma_update(None, "cache_size", pool_cache_kb)?;
            let (r_tx, mut r_rx) = mpsc::channel::<DbTask>(queue_bound);
            let r_handle = thread::Builder::new()
                .name(format!("nookrel-db-reader-{idx}"))
                .spawn(move || {
                    while let Some(task) = r_rx.blocking_recv() {
                        task(&mut r_conn);
                    }
                })
                .map_err(|e| DbError::InvalidConfig(format!("spawn reader thread failed: {e}")))?;
            reader_txs.push(r_tx);
            handles.push(r_handle);
        }

        Ok(Arc::new(Self {
            db_path: db_path.to_path_buf(),
            writer_tx: Some(writer_tx),
            reader_txs,
            next_reader: AtomicUsize::new(0),
            writer_active,
            busy_wait_observer,
            handles: Mutex::new(handles),
        }))
    }

    /// Attach a lock/contention wait observer (e.g. `OpsStatusService::record_sqlite_busy_wait`).
    pub fn set_busy_wait_observer(&self, observer: impl Fn(u64) + Send + Sync + 'static) {
        if let Ok(mut guard) = self.busy_wait_observer.write() {
            *guard = Some(Arc::new(observer));
        }
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    pub fn is_healthy(&self) -> bool {
        self.writer_tx.as_ref().is_some_and(|tx| !tx.is_closed())
            && !self.reader_txs.is_empty()
            && self.reader_txs.iter().all(|tx| !tx.is_closed())
    }

    /// Execute a write closure on the dedicated writer thread without blocking the async runtime.
    pub async fn write<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DbError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let was_contended = self.writer_active.load(Ordering::Acquire);
        let enqueued_at = std::time::Instant::now();
        let obs_lock = Arc::clone(&self.busy_wait_observer);
        let job: DbTask = Box::new(move |conn| {
            let wait_ms = enqueued_at.elapsed().as_millis() as u64;
            if ((was_contended && wait_ms >= 1) || wait_ms >= 5)
                && let Ok(guard) = obs_lock.read()
                && let Some(ref cb) = *guard
            {
                cb(wait_ms);
            }
            let res = f(conn);
            if let Err(DbError::Sqlite(ref sqle)) = res
                && matches!(
                    sqle.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                )
                && let Ok(guard) = obs_lock.read()
                && let Some(ref cb) = *guard
            {
                cb(enqueued_at.elapsed().as_millis().max(1) as u64);
            }
            let _ = tx.send(res);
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
        if self.reader_txs.is_empty() {
            return Err(DbError::WorkerClosed);
        }
        let idx = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.reader_txs.len();
        let sender = &self.reader_txs[idx];
        let (tx, rx) = oneshot::channel();
        let job: DbTask = Box::new(move |conn| {
            let _ = tx.send(f(conn));
        });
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

    /// Reclaim idle SQLite page cache memory and truncate the WAL file across EVERY reader
    /// connection AND the writer connection, then call glibc `malloc_trim(0)` on Linux so
    /// idle RSS returns `<= 35 MiB` cleanly (PRD 13.3 / 14.2 Group 4).
    pub async fn reclaim_idle_memory_and_wal(&self) -> Result<IdleReclaimReport, DbError> {
        let mut readers_shrunk = 0usize;
        for sender in &self.reader_txs {
            let (tx, rx) = oneshot::channel::<Result<(), DbError>>();
            let job: DbTask = Box::new(move |conn| {
                let res = conn
                    .execute_batch("PRAGMA shrink_memory;")
                    .map_err(DbError::from);
                let _ = tx.send(res);
            });
            sender.send(job).await.map_err(|_| DbError::WorkerClosed)?;
            rx.await.map_err(|_| DbError::WorkerClosed)??;
            readers_shrunk += 1;
        }

        let checkpoint = self
            .write(|conn| {
                let (busy, log_frames, checkpointed_frames) =
                    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })?;
                conn.execute_batch("PRAGMA shrink_memory;")?;
                Ok(CheckpointResult {
                    busy,
                    log_frames,
                    checkpointed_frames,
                })
            })
            .await?;

        let malloc_trimmed = reclaim_allocator_memory();
        Ok(IdleReclaimReport {
            checkpoint,
            readers_shrunk,
            malloc_trimmed,
        })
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

    /// Atomically replace the live SQLite database from a verified replica file using SQLite's
    /// Online Backup API on the dedicated writer thread, then ensure schema migrations & WAL
    /// PRAGMAs are applied cleanly (T149).
    pub async fn restore_from_sqlite_file(&self, src_path: PathBuf) -> Result<(), DbError> {
        self.write(move |dst| {
            let src = Connection::open_with_flags(
                &src_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            let backup = Backup::new(&src, dst)?;
            backup.run_to_completion(256, Duration::ZERO, None)?;
            drop(backup);
            drop(src);
            configure_connection(dst, false)?;
            run_migrations(dst, MIGRATIONS, None)?;
            let _ = dst.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            });
            Ok(())
        })
        .await
    }
}
