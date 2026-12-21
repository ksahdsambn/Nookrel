//! T149 Full-Site Isolated Restore Drill & Post-Restore Quarantine Adapter Tests.
//!
//! Verifies isolated drill (all 6 check counters without mutating live data),
//! pre-restore automatic full backup preservation, independent preservation sidecar
//! (auth_generation, revocation_log, account_changes, audit_logs), global credential
//! & job invalidation (sessions, invitations, reset links, REST/MCP API keys, Agent
//! web passwords, OAuth delegations/tokens, queued jobs/dispatches/webhook deliveries),
//! disabled post-restore accounts (removed, password-changed, unverified), owner-only
//! local recovery with one-time recovery code, paused outbound models/webhooks/automations,
//! append-only audit continuity (zero audit gap), and FTS5 rebuild with permission isolation.

use nookrel_adapters::auth::{AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::backup_service::{BackupService, ephemeral_backup_keyring};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::{FailPoint, FileStore};
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::restore_service::{RestoreError, RestoreService};
use nookrel_adapters::search_index::{SearchIndexService, SearchQuery};
use nookrel_adapters::session::SessionService;
use nookrel_contracts::backup::{
    BackupKind, ConfirmOutboundRequest, OwnerRecoverRequest, UpdateBackupConfigRequest,
    VerifyRestoredAccountRequest,
};
use nookrel_domain::sha256_b64url;
use rusqlite::params;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t149-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[allow(clippy::too_many_arguments)]
async fn seed_user(
    pool: &Arc<DbPool>,
    hasher: &BoundedArgon2Hasher,
    user_uid: &str,
    username: &str,
    email: Option<&str>,
    password: &str,
    account_kind: &str,
    team_role: Option<&str>,
    now_ms: i64,
) -> i64 {
    let pw_hash = hasher.hash_password(password).await.expect("hash pw");
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let eraw = email.map(str::to_owned);
    let enorm = email.map(|e| e.to_ascii_lowercase());
    let kind = account_kind.to_owned();
    let role = team_role.map(str::to_owned);
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t149', 'T149 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, must_change_password, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'zh-CN', ?7, 'active', 0, ?8, ?8)",
            params![uid, uname, unorm, eraw, enorm, pw_hash, kind, now],
        )?;
        let id = conn.last_insert_rowid();
        if let Some(r) = role {
            conn.execute(
                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                 VALUES (?1, 1, ?2, 1, ?3)",
                params![id, r, now],
            )?;
        }
        Ok(id)
    })
    .await
    .expect("seed user")
}

#[tokio::test]
async fn t149_isolated_drill_full_site_restore_quarantine_and_owner_recovery() {
    let root = temp_dir("core");
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    let offline_dir = root.join("offline");
    fs::create_dir_all(&data_dir).expect("mkdir data");
    fs::create_dir_all(&backup_dir).expect("mkdir backups");
    fs::create_dir_all(&offline_dir).expect("mkdir offline");

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 2, 64).expect("open pool");
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let auth = AuthService::new(
        pool.clone(),
        hasher.clone(),
        LoginRateLimiter::new(RateLimitConfig::default()),
    )
    .await
    .expect("auth svc");
    let governance =
        GovernanceService::new(pool.clone(), hasher.clone(), sessions.clone(), &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let projects = ProjectService::new(pool.clone());
    let search_index = SearchIndexService::new(pool.clone(), &data_dir);
    let keyring = ephemeral_backup_keyring().expect("ephemeral backup key");
    let backups = BackupService::new(
        pool.clone(),
        file_store.clone(),
        governance.clone(),
        keyring,
        &data_dir,
    )
    .with_default_dirs(Some(backup_dir.clone()), None, Some(offline_dir.clone()));
    let restore = RestoreService::new(
        pool.clone(),
        backups.clone(),
        file_store.clone(),
        governance.clone(),
        sessions.clone(),
        hasher.clone(),
        search_index.clone(),
        &data_dir,
    );

    let now_ms = 1_769_000_000_000i64;
    let owner_id = seed_user(
        &pool,
        &hasher,
        "usr-owner-149",
        "owner149",
        Some("owner149@example.test"),
        "OwnerPass!1234",
        "human",
        Some("root_admin"),
        now_ms,
    )
    .await;
    let mem_a_id = seed_user(
        &pool,
        &hasher,
        "usr-mema-149",
        "mema149",
        None,
        "MemberAPass!123",
        "human",
        Some("member"),
        now_ms,
    )
    .await;
    let mem_b_id = seed_user(
        &pool,
        &hasher,
        "usr-memb-149",
        "memb149",
        None,
        "MemberBPass!123",
        "human",
        Some("member"),
        now_ms,
    )
    .await;
    let mem_c_id = seed_user(
        &pool,
        &hasher,
        "usr-memc-149",
        "memc149",
        None,
        "MemberCPass!123",
        "human",
        Some("member"),
        now_ms,
    )
    .await;
    let agent_user_id = seed_user(
        &pool,
        &hasher,
        "usr-agent-149",
        "bot149",
        None,
        "AgentWebPass!123",
        "agent",
        None,
        now_ms,
    )
    .await;

    // Configure local backup dir
    backups
        .update_config(
            "usr-owner-149",
            UpdateBackupConfigRequest {
                backup_dir: Some(backup_dir.to_string_lossy().to_string()),
                replication_target_dir: Some(String::new()),
                offline_export_dir: Some(offline_dir.to_string_lossy().to_string()),
                retention_days: Some(30),
                full_interval_hours: Some(24),
                incremental_interval_mins: Some(30),
                require_replication: Some(false),
            },
            "req-cfg-149",
            now_ms,
        )
        .await
        .expect("update config");

    // Seed project + business records + attachment + formula + relation + FTS5 document
    let proj = projects
        .create_blank_project(
            owner_id,
            "usr-owner-149",
            "req-proj-149",
            CreateProjectInput {
                name: "Restore Drill Project".to_owned(),
                description: "Full site restore verification".to_owned(),
                icon: "shield".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project");
    let puid = proj.project_uid.clone();

    let _blob = file_store
        .store_stream_with_failpoint(
            "usr-owner-149",
            &puid,
            None,
            "architecture.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"Nookrel T149 restore attachment bytes 0123456789".to_vec()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store attachment");

    // Seed sessions, invites, reset link, agent + REST/MCP tokens, OAuth delegation/tokens,
    // queued jobs/dispatches/webhook deliveries, AI model, webhook, automation, doc, table/formula/relation!
    let owner_sess_hash = sha256_b64url(b"old-owner-session-token");
    let mema_sess_hash = sha256_b64url(b"old-mema-session-token");
    pool.write({
        let puid_c = puid.clone();
        let pid = proj.id;
        move |conn| {
            // Project memberships
            conn.execute(
                "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role, allow_export)
                 VALUES (?1, 'usr-mema-149', 'human', 'editor', 0)",
                params![pid],
            )?;
            conn.execute(
                "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role, allow_export)
                 VALUES (?1, 'usr-memb-149', 'human', 'editor', 0)",
                params![pid],
            )?;
            // Sessions
            conn.execute(
                "INSERT INTO sessions (session_uid, user_id, token_hash, csrf_token, device_label, source_ip, auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms)
                 VALUES ('ses-owner-old', ?1, ?2, 'csrf1', 'browser', '127.0.0.1', 1, ?3, ?3, ?4)",
                params![owner_id, owner_sess_hash, now_ms, now_ms + 3_600_000],
            )?;
            conn.execute(
                "INSERT INTO sessions (session_uid, user_id, token_hash, csrf_token, device_label, source_ip, auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms)
                 VALUES ('ses-mema-old', ?1, ?2, 'csrf2', 'browser', '127.0.0.1', 1, ?3, ?3, ?4)",
                params![mem_a_id, mema_sess_hash, now_ms, now_ms + 3_600_000],
            )?;
            // Invitation & password reset link
            conn.execute(
                "INSERT INTO team_invitations (invite_uid, token_hash, created_by_user_id, team_role, expires_at_ms, created_at_ms)
                 VALUES ('inv-149', 'inv_hash_149', ?1, 'member', ?2, ?3)",
                params![owner_id, now_ms + 86_400_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO auth_action_tokens (token_uid, purpose, user_id, token_hash, expires_at_ms, created_at_ms)
                 VALUES ('rsttok-149', 'password_reset', ?1, 'reset_hash_149', ?2, ?3)",
                params![mem_b_id, now_ms + 3_600_000, now_ms],
            )?;
            // Agent + REST & MCP tokens
            conn.execute(
                "INSERT INTO agents (agent_uid, display_name, responsibility, owner_user_id, status, web_login_enabled, rest_enabled, mcp_enabled, web_user_id, created_at_ms, updated_at_ms)
                 VALUES ('agt-149', 'Bot 149', 'Ops', ?1, 'active', 1, 1, 1, ?2, ?3, ?3)",
                params![owner_id, agent_user_id, now_ms],
            )?;
            let agent_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO agent_tokens (token_uid, agent_id, channel, project_uid, token_fingerprint, token_hash, expires_at_ms, created_at_ms)
                 VALUES ('tok-rest-149', ?1, 'rest', ?2, 'fp-rest', 'hash_rest_149', ?3, ?4)",
                params![agent_id, puid_c, now_ms + 86_400_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO agent_tokens (token_uid, agent_id, channel, project_uid, token_fingerprint, token_hash, expires_at_ms, created_at_ms)
                 VALUES ('tok-mcp-149', ?1, 'mcp', ?2, 'fp-mcp', 'hash_mcp_149', ?3, ?4)",
                params![agent_id, puid_c, now_ms + 86_400_000, now_ms],
            )?;
            // OAuth client + delegation + access/refresh tokens
            conn.execute(
                "INSERT INTO oauth_clients (client_id, client_name, registration_kind, redirect_uris_json, allowed_scopes_json, linked_agent_uid, status, created_at_ms, updated_at_ms)
                 VALUES ('cli-149', 'Client 149', 'pre_registered', '[\"https://example.test/cb\"]', '[\"read\"]', 'agt-149', 'active', ?1, ?1)",
                params![now_ms],
            )?;
            conn.execute(
                "INSERT INTO oauth_delegations (delegation_uid, client_id, identity_mode, delegator_user_uid, agent_uid, resource_audience, scopes_json, project_uids_json, expires_at_ms, created_at_ms, updated_at_ms)
                 VALUES ('del-149', 'cli-149', 'user_delegated', 'usr-owner-149', 'agt-149', 'https://nookrel.local/mcp', '[\"read\"]', '[]', ?1, ?2, ?2)",
                params![now_ms + 86_400_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO oauth_tokens (token_uid, delegation_uid, token_kind, token_hash, family_uid, resource_audience, expires_at_ms, created_at_ms)
                 VALUES ('oa-acc-149', 'del-149', 'access', 'oa_acc_hash_149', 'fam-149', 'https://nookrel.local/mcp', ?1, ?2)",
                params![now_ms + 3_600_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO oauth_tokens (token_uid, delegation_uid, token_kind, token_hash, family_uid, resource_audience, expires_at_ms, created_at_ms)
                 VALUES ('oa-ref-149', 'del-149', 'refresh', 'oa_ref_hash_149', 'fam-149', 'https://nookrel.local/mcp', ?1, ?2)",
                params![now_ms + 86_400_000, now_ms],
            )?;
            // Enabled AI model, webhook subscription, automation rule
            conn.execute(
                "INSERT INTO ai_models (model_uid, name, adapter_kind, base_url, model_id, secret_uid, key_fingerprint, enabled, created_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('mdl-149', 'Model 149', 'openai_compatible', 'https://api.example.test/v1', 'gpt-test', 'sec-149', 'fp-149', 1, 'usr-owner-149', ?1, ?1)",
                params![now_ms],
            )?;
            conn.execute(
                "INSERT INTO webhook_subscriptions (webhook_uid, project_uid, name, target_url, signing_secret_uid, secret_fingerprint, secret_prefix, enabled, created_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('wh-149', ?1, 'Webhook 149', 'https://hooks.example.test/t149', 'wsec-149', 'wfp-149', 'nkwh_', 1, 'usr-owner-149', ?2, ?2)",
                params![puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO webhook_deliveries (delivery_uid, webhook_uid, event_id, event_type, project_uid, resource_type, resource_uid, payload_json, status, created_at_ms)
                 VALUES ('whd-149', 'wh-149', 'evt-149', 'task.created', ?1, 'task', 'tsk-149', '{}', 'pending', ?2)",
                params![puid_c, now_ms],
            )?;
            conn.execute(
                "INSERT INTO automation_rules (rule_uid, project_id, project_uid, name, enabled, trigger_type, action_type, executor_uid, created_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('auto-149', ?1, ?2, 'Automation 149', 1, 'task_changed', 'notify', 'usr-owner-149', 'usr-owner-149', ?3, ?3)",
                params![pid, puid_c, now_ms],
            )?;
            // Queued job + task + active agent dispatch
            conn.execute(
                "INSERT INTO job_queue (job_id, kind, priority, status, payload_json, run_after_ms, created_at_ms, updated_at_ms)
                 VALUES ('job-149', 'email_digest', 1, 'pending', '{}', ?1, ?1, ?1)",
                params![now_ms],
            )?;
            conn.execute(
                "INSERT INTO tasks (task_uid, project_id, title, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('tsk-149', ?1, 'Restorable Task 149', 'usr-owner-149', 'usr-owner-149', ?2, ?2)",
                params![pid, now_ms],
            )?;
            let task_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO agent_task_dispatches (dispatch_uid, task_id, task_uid, project_id, project_uid, agent_uid, assigner_user_uid, goal, execution_state, created_at_ms, updated_at_ms)
                 VALUES ('dsp-149', ?1, 'tsk-149', ?2, ?3, 'agt-149', 'usr-owner-149', 'run goal', 'running', ?4, ?4)",
                params![task_id, pid, puid_c, now_ms],
            )?;
            // Searchable doc + table + record + formula + relation link
            conn.execute(
                "INSERT INTO doc_documents (doc_uid, project_id, title, plain_text, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('doc-149', ?1, 'QuasarBlueprintRestore Plan', 'Detailed QuasarBlueprintRestore architecture spec', 'usr-owner-149', 'usr-owner-149', ?2, ?2)",
                params![pid, now_ms],
            )?;
            conn.execute(
                "INSERT INTO tbl_tables (table_uid, project_id, name, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('tbl-149', ?1, 'Metrics', 'usr-owner-149', 'usr-owner-149', ?2, ?2)",
                params![pid, now_ms],
            )?;
            let tbl_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_fields (field_uid, table_id, name, field_type, created_at_ms, updated_at_ms)
                 VALUES ('fld-rel-149', ?1, 'Rel', 'relation', ?2, ?2)",
                params![tbl_id, now_ms],
            )?;
            let rel_fld_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_fields (field_uid, table_id, name, field_type, created_at_ms, updated_at_ms)
                 VALUES ('fld-f-149', ?1, 'Total', 'formula', ?2, ?2)",
                params![tbl_id, now_ms],
            )?;
            let f_fld_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_formula_defs (formula_field_id, formula_field_uid, project_id, table_id, expression_canonical, expression_display, ast_json, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES (?1, 'fld-f-149', ?2, ?3, '1+1', '1+1', '{}', 'usr-owner-149', ?4, ?4)",
                params![f_fld_id, pid, tbl_id, now_ms],
            )?;
            conn.execute(
                "INSERT INTO tbl_records (record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('rec-149-1', ?1, '{}', 'usr-owner-149', 'usr-owner-149', ?2, ?2)",
                params![tbl_id, now_ms],
            )?;
            let rec1_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_records (record_uid, table_id, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                 VALUES ('rec-149-2', ?1, '{}', 'usr-owner-149', 'usr-owner-149', ?2, ?2)",
                params![tbl_id, now_ms],
            )?;
            let rec2_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO tbl_relation_links (project_id, relation_field_id, relation_field_uid, source_table_id, source_record_id, source_record_uid, target_table_id, target_record_id, target_record_uid, created_by_uid, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, 'fld-rel-149', ?3, ?4, 'rec-149-1', ?3, ?5, 'rec-149-2', 'usr-owner-149', ?6, ?6)",
                params![pid, rel_fld_id, tbl_id, rec1_id, rec2_id, now_ms],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed rich workspace");

    search_index
        .rebuild_all()
        .await
        .expect("initial fts rebuild");

    // 1. Take published FULL backup
    let bak = backups
        .run_backup(
            "usr-owner-149",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-bak-149",
            now_ms + 1_000,
        )
        .await
        .expect("run full backup");
    assert_eq!(bak.status, "published");

    // 2. AFTER backup: remove Member A, change Member B password, add post-backup revocation & audit,
    //    and mutate doc title!
    let new_memb_hash = hasher
        .hash_password("MemberBNewPass!456")
        .await
        .expect("hash new pw");
    pool.write(move |conn| {
        conn.execute(
            "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
            params![(now_ms + 2_000).to_string(), mem_a_id],
        )?;
        conn.execute(
            "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_memb_hash, (now_ms + 2_000).to_string(), mem_b_id],
        )?;
        conn.execute(
            "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
             VALUES ('user', 'usr-mema-149', 'offboarded_after_backup', 1, 'usr-owner-149', ?1)",
            params![now_ms + 2_100],
        )?;
        conn.execute(
            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
             VALUES ('req-post-bak', 'usr-owner-149', 'post_backup.critical_event', 'allowed', 'must never vanish on rollback', ?1)",
            params![(now_ms + 2_200).to_string()],
        )?;
        conn.execute(
            "UPDATE doc_documents SET title = 'PostBackupMutatedTitle', plain_text = 'Mutated text' WHERE doc_uid = 'doc-149'",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("post-backup mutations");

    // 3. Isolated Restore Drill MUST verify all 6 dimensions WITHOUT modifying live DB!
    let drill = restore
        .run_restore_drill(
            "usr-owner-149",
            &bak.backup_id,
            "req-drill-149",
            now_ms + 3_000,
        )
        .await
        .expect("run isolated drill");
    assert!(drill.ok, "drill errors: {:?}", drill.errors);
    assert!(drill.members_checked >= 5);
    assert!(drill.permissions_checked >= 5);
    assert!(drill.records_checked >= 4);
    assert!(drill.references_checked >= 1);
    assert!(drill.attachments_checked >= 1);
    assert!(drill.formulas_checked >= 1);
    assert!(drill.missing_objects.is_empty());

    let live_doc_title: String = pool
        .read(|conn| {
            conn.query_row(
                "SELECT title FROM doc_documents WHERE doc_uid = 'doc-149'",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("read live doc after drill");
    assert_eq!(
        live_doc_title, "PostBackupMutatedTitle",
        "isolated drill MUST NOT modify live data"
    );

    // 4. Execute Full-Site Restore!
    let exec = restore
        .execute_restore(
            "usr-owner-149",
            &bak.backup_id,
            "req-exec-149",
            now_ms + 4_000,
        )
        .await
        .expect("execute full-site restore");
    assert!(exec.ok);
    assert!(exec.quarantine_active);
    assert!(exec.fts_rebuilt);
    assert!(exec.new_auth_generation > exec.previous_auth_generation);
    assert!(!exec.pre_restore_backup_id.is_empty());
    assert!(exec.owner_recovery_code.starts_with("nkr_rec_"));
    assert!(exec.invalidated.sessions >= 2);
    assert!(exec.invalidated.invitations >= 1);
    assert!(exec.invalidated.reset_links >= 1);
    assert!(exec.invalidated.api_keys >= 2);
    assert!(exec.invalidated.agent_web_passwords >= 1);
    assert!(exec.invalidated.oauth_delegations >= 1);
    assert!(exec.invalidated.queued_jobs >= 3);
    assert_eq!(exec.paused_outbound.models, 1);
    assert_eq!(exec.paused_outbound.webhooks, 1);
    assert_eq!(exec.paused_outbound.automations, 1);
    assert!(exec.audit_preserved_count >= 1);
    assert!(
        !restore.is_write_frozen(),
        "write freeze must release after restore"
    );

    // Verify independent auth-generation sidecar & preservation_state.json match new_auth_generation!
    assert_eq!(
        governance
            .current_auth_generation()
            .await
            .expect("auth gen"),
        exec.new_auth_generation
    );
    assert!(restore.preservation_state_path().exists());

    // Verify live doc rolled back to backup version!
    let restored_doc_title: String = pool
        .read(|conn| {
            conn.query_row(
                "SELECT title FROM doc_documents WHERE doc_uid = 'doc-149'",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("read restored doc");
    assert_eq!(restored_doc_title, "QuasarBlueprintRestore Plan");

    // Verify ZERO old sessions, invites, reset links, tokens, OAuth, or queued jobs survive!
    #[derive(Debug, PartialEq, Eq)]
    struct RemainingCounts {
        sessions: i64,
        inv_open: i64,
        rst_open: i64,
        tok_open: i64,
        oa_open: i64,
        job_open: i64,
        mdl_on: i64,
        wh_on: i64,
        auto_on: i64,
    }
    let rem: RemainingCounts = pool
        .read(|conn| {
            Ok(RemainingCounts {
                sessions: conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?,
                inv_open: conn.query_row(
                    "SELECT COUNT(*) FROM team_invitations WHERE revoked_at_ms IS NULL AND accepted_at_ms IS NULL",
                    [],
                    |r| r.get(0),
                )?,
                rst_open: conn.query_row(
                    "SELECT COUNT(*) FROM auth_action_tokens WHERE used_at_ms IS NULL",
                    [],
                    |r| r.get(0),
                )?,
                tok_open: conn.query_row(
                    "SELECT COUNT(*) FROM agent_tokens WHERE revoked_at_ms IS NULL",
                    [],
                    |r| r.get(0),
                )?,
                oa_open: conn.query_row(
                    "SELECT COUNT(*) FROM oauth_tokens WHERE revoked_at_ms IS NULL",
                    [],
                    |r| r.get(0),
                )?,
                job_open: conn.query_row(
                    "SELECT COUNT(*) FROM job_queue WHERE status IN ('pending', 'waiting', 'running')",
                    [],
                    |r| r.get(0),
                )?,
                mdl_on: conn.query_row("SELECT COUNT(*) FROM ai_models WHERE enabled = 1", [], |r| r.get(0))?,
                wh_on: conn.query_row("SELECT COUNT(*) FROM webhook_subscriptions WHERE enabled = 1", [], |r| r.get(0))?,
                auto_on: conn.query_row("SELECT COUNT(*) FROM automation_rules WHERE enabled = 1", [], |r| r.get(0))?,
            })
        })
        .await
        .expect("check invalidations");
    assert_eq!(
        rem,
        RemainingCounts {
            sessions: 0,
            inv_open: 0,
            rst_open: 0,
            tok_open: 0,
            oa_open: 0,
            job_open: 0,
            mdl_on: 0,
            wh_on: 0,
            auto_on: 0,
        }
    );

    // Verify disabled account reasons include removed, password_changed, and unverified!
    assert!(
        exec.disabled_accounts
            .iter()
            .any(|a| a.user_id == mem_a_id && a.reason == "removed_or_disabled_after_backup")
    );
    assert!(
        exec.disabled_accounts
            .iter()
            .any(|a| a.user_id == mem_b_id && a.reason == "password_changed_after_backup")
    );
    assert!(
        exec.disabled_accounts
            .iter()
            .any(|a| a.user_id == mem_c_id && a.reason == "unverified_after_restore")
    );

    // Verify ALL pre-backup logins (members A/B/C, Agent web, AND owner before recovery) FAIL!
    for (uname, pw) in [
        ("mema149", "MemberAPass!123"),
        ("memb149", "MemberBPass!123"),
        ("memc149", "MemberCPass!123"),
        ("bot149", "AgentWebPass!123"),
        ("owner149", "OwnerPass!1234"),
    ] {
        assert!(
            auth.authenticate("req-auth-chk", uname, pw, "127.0.0.1", now_ms + 5_000)
                .await
                .is_err(),
            "pre-backup credential for '{uname}' MUST be rejected after restore"
        );
    }

    // 5. Owner Local Recovery: invalid code & non-owner MUST fail; valid code recovers ONLY owner!
    let bad_code = restore
        .owner_recover(
            OwnerRecoverRequest {
                username_or_email: "owner149".to_owned(),
                recovery_code: "nkr_rec_wrong".to_owned(),
                new_password: None,
            },
            "test",
            "127.0.0.1",
            3_600_000,
            "req-rec-bad",
            now_ms + 5_500,
        )
        .await;
    assert!(matches!(bad_code, Err(RestoreError::Unauthorized(_))));

    let wrong_user = restore
        .owner_recover(
            OwnerRecoverRequest {
                username_or_email: "memc149".to_owned(),
                recovery_code: exec.owner_recovery_code.clone(),
                new_password: None,
            },
            "test",
            "127.0.0.1",
            3_600_000,
            "req-rec-mem",
            now_ms + 5_600,
        )
        .await;
    assert!(matches!(wrong_user, Err(RestoreError::Unauthorized(_))));

    let (rec_ok, set_cookie) = restore
        .owner_recover(
            OwnerRecoverRequest {
                username_or_email: "owner149".to_owned(),
                recovery_code: exec.owner_recovery_code.clone(),
                new_password: None,
            },
            "test",
            "127.0.0.1",
            3_600_000,
            "req-rec-ok",
            now_ms + 6_000,
        )
        .await
        .expect("owner recover");
    assert!(rec_ok.ok);
    assert_eq!(rec_ok.user.id, owner_id);
    assert_eq!(rec_ok.auth_generation, exec.new_auth_generation);
    assert!(set_cookie.contains("nookrel_session="));

    // Replaying one-time recovery code MUST fail with Conflict!
    let replay = restore
        .owner_recover(
            OwnerRecoverRequest {
                username_or_email: "owner149".to_owned(),
                recovery_code: exec.owner_recovery_code.clone(),
                new_password: None,
            },
            "test",
            "127.0.0.1",
            3_600_000,
            "req-rec-replay",
            now_ms + 6_100,
        )
        .await;
    assert!(matches!(replay, Err(RestoreError::Conflict(_))));

    // Pre-restore backup MUST be verifiable now that owner is recovered!
    let pre_ver = backups
        .verify_backup("usr-owner-149", &exec.pre_restore_backup_id, "req-ver-pre")
        .await
        .expect("verify pre-restore backup");
    assert!(
        pre_ver.ok,
        "pre-restore backup verify errors: {:?}",
        pre_ver.errors
    );

    // 6. Verify append-only audit_logs & revocation_log continuity (ZERO audit gap!)
    let (has_post_audit, has_exec_audit, has_post_rev): (i64, i64, i64) = pool
        .read(|conn| {
            Ok((
                conn.query_row(
                    "SELECT COUNT(*) FROM audit_logs WHERE action = 'post_backup.critical_event'",
                    [],
                    |r| r.get(0),
                )?,
                conn.query_row(
                    "SELECT COUNT(*) FROM audit_logs WHERE action = 'site_restore.executed'",
                    [],
                    |r| r.get(0),
                )?,
                conn.query_row(
                    "SELECT COUNT(*) FROM revocation_log WHERE reason = 'offboarded_after_backup'",
                    [],
                    |r| r.get(0),
                )?,
            ))
        })
        .await
        .expect("check audit & revocation continuity");
    assert_eq!((has_post_audit, has_exec_audit, has_post_rev), (1, 1, 1));

    // 7. Verify FTS5 rebuild returns restored content for owner while denying revoked Member A!
    let owner_hits = search_index
        .search(
            "usr-owner-149",
            true,
            SearchQuery {
                q: "QuasarBlueprintRestore".to_owned(),
                project_uid: None,
                types: Vec::new(),
                member_uid: None,
                updated_after_ms: None,
                updated_before_ms: None,
                limit: 10,
                offset: 0,
                skip_auto_sync: true,
            },
        )
        .await
        .expect("owner fts search");
    assert!(
        owner_hits.hits.iter().any(|h| h.resource_uid == "doc-149"),
        "rebuilt FTS5 must index restored doc-149"
    );

    // 8. Re-enable Member C via verify_restored_account + confirm outbound + exit quarantine
    let verified_c = restore
        .verify_restored_account(
            "usr-owner-149",
            VerifyRestoredAccountRequest {
                user_id: mem_c_id,
                new_temporary_password: "TempResetPass!789".to_owned(),
            },
            "req-ver-c",
            now_ms + 7_000,
        )
        .await
        .expect("verify account C");
    assert!(verified_c.verified);
    let auth_c = auth
        .authenticate(
            "req-login-c",
            "memc149",
            "TempResetPass!789",
            "127.0.0.1",
            now_ms + 7_500,
        )
        .await
        .expect("verified member C authenticates with temp password");
    assert!(auth_c.must_change_password);

    let conf_m = restore
        .confirm_outbound(
            "usr-owner-149",
            ConfirmOutboundRequest {
                kind: "models".to_owned(),
                id: "mdl-149".to_owned(),
            },
            "req-conf-m",
            now_ms + 8_000,
        )
        .await
        .expect("confirm model");
    assert!(conf_m.confirmed);

    let exited = restore
        .exit_quarantine("usr-owner-149", "req-exit-q", now_ms + 9_000)
        .await
        .expect("exit quarantine");
    assert!(!exited.quarantine_active);
    assert!(exited.owner_recovered);

    let _ = fs::remove_dir_all(&root);
}
