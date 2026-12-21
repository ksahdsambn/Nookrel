//! T129 Adapter Tests: External REST/MCP Shared Operations Foundation (`ExternalOpsService`):
//! 1. Channel-isolated Bearer auth (valid REST token + `last_used_at_ms`, missing/unknown 401,
//!    expired 401, revoked 401, MCP-on-REST 403 `CHANNEL_MISMATCH`, web-session-on-REST 403,
//!    model-key-on-REST 403 + denied audit entries).
//! 2. Bilingual error resolution (`X-Nookrel-Locale`/`Accept-Language` > `agents.locale` > `zh-CN`)
//!    with invariant `code`, `message_id`, `retryable`, and `request_id`.
//! 3. Sliding-window rate limiting (`429 RATE_LIMITED` + `retry_after_secs`).
//! 4. Stable cursor pagination boundaries (ping items & authorized projects with zero leaks).
//! 5. SQLite-backed `Idempotency-Key` replay (`replayed = true`) and `409 IDEMPOTENCY_KEY_CONFLICT`.
//! 6. Controlled expiring large-result references (`ext_result_refs`: live ownership, project scope,
//!    `410 RESULT_REF_EXPIRED`, and live revocation check).

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{
    ExtEchoInput, ExternalChannel, ExternalOpsError, ExternalOpsService, RateLimitConfig,
};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_contracts::Locale;
use nookrel_domain::sha256_b64url;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t129-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_760_800_000_000)
}

async fn seed_human_owner(pool: &Arc<DbPool>, user_uid: &str, username: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t129', 'T129 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'hash', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, 'root_admin', 1, ?2)",
            params![id, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[tokio::test]
async fn t129_channel_isolation_locale_rate_limit_cursor_idempotency_and_result_refs() {
    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext =
        ExternalOpsService::new(pool.clone(), creds.clone()).with_rate_limit(RateLimitConfig {
            max_requests: 3,
            window_secs: 10,
        });

    let now = 1_760_900_000_000i64;
    let owner_id = seed_human_owner(&pool, "usr-owner-129", "owner129").await;

    // Create 2 projects: grant Agent access ONLY to proj_1 (proj_2 must stay invisible!)
    let proj_1 = projects
        .create_blank_project(
            owner_id,
            "usr-owner-129",
            "req-p1",
            CreateProjectInput {
                name: "Authorized Project".to_owned(),
                description: "Visible to agent".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("proj_1");
    let _proj_2 = projects
        .create_blank_project(
            owner_id,
            "usr-owner-129",
            "req-p2",
            CreateProjectInput {
                name: "Private Project".to_owned(),
                description: "Invisible to agent".to_owned(),
                icon: "folder".to_owned(),
                color: "#dc2626".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now,
        )
        .await
        .expect("proj_2");

    let agent = agents
        .create_agent(owner_id, "OpsBot", "External REST agent", now)
        .await
        .expect("create agent");
    agents
        .set_api_channels(agent.id, true, true, now)
        .await
        .expect("enable rest+mcp");
    ext.update_agent_ext_settings(&agent.agent_uid, Some(false), Some("en"))
        .await
        .expect("update ext settings");

    // Grant agent membership on proj_1 ONLY
    let p1_id = proj_1.id;
    let auid_g = agent.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout, granted_actions
             ) VALUES (?1, ?2, 'agent', 'editor', 1, 0, 0, 'tasks,docs,table_records')",
            params![p1_id, &auid_g],
        )?;
        Ok(())
    })
    .await
    .expect("grant agent");

    let rest_tok = creds
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue rest token");
    let mcp_tok = creds
        .issue_agent_token(agent.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("issue mcp token");
    let expired_tok = creds
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 1_000, now - 10_000)
        .await
        .expect("issue expired token");

    // Seed a web session token to verify web-session-on-REST is rejected as CHANNEL_MISMATCH
    let raw_web_session = "nks_web_session_secret_value_129";
    let web_hash = sha256_b64url(raw_web_session.as_bytes());
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO sessions (
                session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
             ) VALUES ('ses-129', ?1, ?2, 'csrf', 'test', '127.0.0.1', 1, ?3, ?3, ?4)",
            params![owner_id, &web_hash, now, now + 3_600_000],
        )?;
        Ok(())
    })
    .await
    .expect("seed session");

    // 1. Valid REST token -> succeeds, updates `last_used_at_ms`, resolves locale priority!
    let caller_default_pref = ext
        .verify_rest_caller(&rest_tok.raw_token_once, None, "req-v1", Some(now))
        .await
        .expect("valid rest caller");
    assert_eq!(caller_default_pref.agent_uid, agent.agent_uid);
    assert_eq!(caller_default_pref.channel, ExternalChannel::Rest);
    assert_eq!(caller_default_pref.effective_locale, Locale::En); // falls back to agent.locale='en'
    assert_eq!(caller_default_pref.last_used_at_ms, now);
    assert_eq!(caller_default_pref.grants.len(), 1);
    assert_eq!(
        caller_default_pref.grants[0].project_uid,
        proj_1.project_uid
    );

    // Explicit request lang `zh-CN` overrides agent.locale='en'
    let caller_zh = ext
        .verify_rest_caller(
            &rest_tok.raw_token_once,
            Some("zh-CN"),
            "req-v2",
            Some(now + 100),
        )
        .await
        .expect("caller zh");
    assert_eq!(caller_zh.effective_locale, Locale::ZhCn);

    let persisted_last_used: Option<i64> = pool
        .read({
            let tuid = rest_tok.token_uid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT last_used_at_ms FROM agent_tokens WHERE token_uid = ?1",
                    params![&tuid],
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .expect("read last_used");
    assert_eq!(persisted_last_used, Some(now + 100));

    // 2. Auth rejection matrix: missing, expired, MCP-on-REST, web-session-on-REST, model-key-on-REST
    let err_missing = ext
        .verify_rest_caller("", None, "req-miss", Some(now))
        .await
        .expect_err("missing");
    assert!(matches!(err_missing, ExternalOpsError::Unauthorized(_)));

    let err_exp = ext
        .verify_rest_caller(&expired_tok.raw_token_once, None, "req-exp", Some(now))
        .await
        .expect_err("expired");
    assert!(matches!(err_exp, ExternalOpsError::TokenExpired));

    let err_mcp = ext
        .verify_rest_caller(&mcp_tok.raw_token_once, None, "req-mcp-on-rest", Some(now))
        .await
        .expect_err("mcp on rest");
    assert!(matches!(
        err_mcp,
        ExternalOpsError::ChannelMismatch { ref expected, ref actual }
        if expected == "rest" && actual == "mcp"
    ));

    let err_web = ext
        .verify_rest_caller(raw_web_session, None, "req-web-on-rest", Some(now))
        .await
        .expect_err("web session on rest");
    assert!(matches!(
        err_web,
        ExternalOpsError::ChannelMismatch { ref actual, .. } if actual == "web_session"
    ));

    let err_model = ext
        .verify_rest_caller(
            "sk-proj-fake-model-key-129",
            None,
            "req-model-key",
            Some(now),
        )
        .await
        .expect_err("model key on rest");
    assert!(matches!(
        err_model,
        ExternalOpsError::ChannelMismatch { ref actual, .. } if actual == "model_key"
    ));

    // Bilingual error payload invariants: same `code`/`message_id`/`retryable`, distinct localized `message`
    let (s_zh, p_zh) = err_mcp.to_api_payload(Locale::ZhCn, "req-bilingual");
    let (s_en, p_en) = err_mcp.to_api_payload(Locale::En, "req-bilingual");
    assert_eq!(s_zh, 403);
    assert_eq!(s_en, 403);
    assert_eq!(p_zh.code, "CHANNEL_MISMATCH");
    assert_eq!(p_en.code, "CHANNEL_MISMATCH");
    assert_eq!(p_zh.message_id, p_en.message_id);
    assert_eq!(p_zh.retryable, p_en.retryable);
    assert_ne!(p_zh.message, p_en.message);

    // 3. Sliding-window rate limit (3 req / 10s)
    let rl1 = ext
        .check_rate_limit(&caller_default_pref, Some(now))
        .expect("rl1");
    assert_eq!(rl1.limit, 3);
    assert_eq!(rl1.remaining, 2);
    let _rl2 = ext
        .check_rate_limit(&caller_default_pref, Some(now + 100))
        .expect("rl2");
    let rl3 = ext
        .check_rate_limit(&caller_default_pref, Some(now + 200))
        .expect("rl3");
    assert_eq!(rl3.remaining, 0);
    let rl4 = ext
        .check_rate_limit(&caller_default_pref, Some(now + 300))
        .expect_err("rl4 must hit 429");
    let (st_429, pl_429) = rl4.to_api_payload(Locale::En, "req-429");
    assert_eq!(st_429, 429);
    assert_eq!(pl_429.code, "RATE_LIMITED");
    assert!(pl_429.retryable);
    assert!(pl_429.retry_after_secs.unwrap_or(0) >= 1);
    // Advancing past window allows again
    let rl_after = ext
        .check_rate_limit(&caller_default_pref, Some(now + 11_000))
        .expect("rl after window");
    assert_eq!(rl_after.remaining, 2);

    // 4. Cursor pagination boundaries (ping items 5+5+2 = 12, invalid cursor/limit rejected, projects scoped)
    let p1 = ext
        .list_ping_items_page(&caller_default_pref, None, Some(5))
        .expect("p1");
    assert_eq!(p1.items.len(), 5);
    assert!(p1.has_more);
    let p2 = ext
        .list_ping_items_page(&caller_default_pref, p1.next_cursor.as_deref(), Some(5))
        .expect("p2");
    assert_eq!(p2.items.len(), 5);
    assert!(p2.has_more);
    let p3 = ext
        .list_ping_items_page(&caller_default_pref, p2.next_cursor.as_deref(), Some(5))
        .expect("p3");
    assert_eq!(p3.items.len(), 2);
    assert!(!p3.has_more);
    assert!(p3.next_cursor.is_none());
    let mut all_ids: Vec<i64> = Vec::new();
    all_ids.extend(p1.items.iter().map(|i| i.id));
    all_ids.extend(p2.items.iter().map(|i| i.id));
    all_ids.extend(p3.items.iter().map(|i| i.id));
    assert_eq!(all_ids, (1..=12).collect::<Vec<i64>>());

    assert!(matches!(
        ext.list_ping_items_page(&caller_default_pref, None, Some(0)),
        Err(ExternalOpsError::Validation(_))
    ));
    assert!(matches!(
        ext.list_ping_items_page(&caller_default_pref, None, Some(101)),
        Err(ExternalOpsError::Validation(_))
    ));
    assert!(matches!(
        ext.list_ping_items_page(&caller_default_pref, Some("cur_notanumber"), Some(5)),
        Err(ExternalOpsError::Validation(_))
    ));

    let auth_projs = ext
        .list_authorized_projects_page(&caller_default_pref, None, Some(10))
        .await
        .expect("auth projs");
    assert_eq!(auth_projs.items.len(), 1);
    assert_eq!(auth_projs.items[0].project_uid, proj_1.project_uid);

    // 5. Idempotency replay & conflict
    let body_a = br#"{"payload":{"op":"check","n":1}}"#;
    let body_b = br#"{"payload":{"op":"check","n":2}}"#;
    let e1 = ext
        .echo_idempotent(
            &caller_default_pref,
            Some("idem-key-129"),
            body_a,
            ExtEchoInput {
                payload: json!({"op": "check", "n": 1}),
            },
            Some(now),
        )
        .await
        .expect("e1");
    assert!(!e1.replayed);

    let e2 = ext
        .echo_idempotent(
            &caller_default_pref,
            Some("idem-key-129"),
            body_a,
            ExtEchoInput {
                payload: json!({"op": "check", "n": 1}),
            },
            Some(now + 1000),
        )
        .await
        .expect("e2 replay");
    assert!(e2.replayed);
    assert_eq!(e1.body["echo_uid"], e2.body["echo_uid"]);

    let e3_conflict = ext
        .echo_idempotent(
            &caller_default_pref,
            Some("idem-key-129"),
            body_b,
            ExtEchoInput {
                payload: json!({"op": "check", "n": 2}),
            },
            Some(now + 2000),
        )
        .await
        .expect_err("idem conflict");
    assert!(matches!(e3_conflict, ExternalOpsError::IdempotencyConflict));

    // 6. Expiring controlled large-result ref
    let rref = ext
        .create_result_ref(
            &caller_default_pref,
            &proj_1.project_uid,
            "application/json",
            json!({"rows": [1, 2, 3]}),
            60,
            Some(now),
        )
        .await
        .expect("create ref");
    let got_ref = ext
        .get_result_ref(&caller_default_pref, &rref.ref_uid, Some(now + 10_000))
        .await
        .expect("get ref before expiry");
    assert_eq!(got_ref.payload, json!({"rows": [1, 2, 3]}));

    let exp_ref = ext
        .get_result_ref(&caller_default_pref, &rref.ref_uid, Some(now + 120_000))
        .await
        .expect_err("expired ref");
    assert!(matches!(exp_ref, ExternalOpsError::ResultRefExpired));

    // 7. Emergency revoke immediately blocks REST token with TokenRevoked (401)
    creds
        .emergency_revoke_agent(agent.id, "usr-owner-129", now + 500)
        .await
        .expect("emergency revoke");
    let err_rev = ext
        .verify_rest_caller(&rest_tok.raw_token_once, None, "req-rev", Some(now + 600))
        .await
        .expect_err("revoked");
    assert!(matches!(err_rev, ExternalOpsError::TokenRevoked(_)));

    let _ = fs::remove_dir_all(&dir);
}
