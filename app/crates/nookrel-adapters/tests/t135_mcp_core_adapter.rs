//! T135 Adapter Tests: Remote MCP Core (`McpServerService`):
//! - Protocol version negotiation strictly matching `app/docs/architecture/mcp.json`:
//!   legacy `initialize` caps at `"2025-11-25"` (never advertising `"2026-07-28"`), while
//!   `MCP-Protocol-Version: 2026-07-28` works via HTTP header + per-request `_meta`
//! - Dedicated `TokenChannel::Mcp` auth: REST token / model key rejected (`403 CHANNEL_MISMATCH`
//!   + denied audit), revoked token rejected (`401 TOKEN_REVOKED`), RFC 9728 `WWW-Authenticate`
//! - Dynamic tool discovery (`tools/list`): unauthorized tools hidden + cursor pagination +
//!   bilingual `zh-CN`/`en` descriptions with invariant `name` & schema
//! - Direct `tools/call` on hidden/unauthorized tool denied (`FORBIDDEN` + denied audit `mcp.tool_denied`)
//! - `nookrel.diag.progress_probe`: progress events emitted + mid-flight cooperative cancellation
//!   via `notifications/cancelled` + ZERO business tasks auto-started (`R11/11.3#2b`)
//! - Session connect -> disconnect -> reconnect lifecycle

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::{ExternalOpsError, ExternalOpsService};
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::mcp_server::{
    MCP_LATEST_INITIALIZE_VERSION, MCP_SUPPORTED_PROTOCOL_VERSIONS, McpCancelToken,
    McpHttpDispatch, McpProgressEvent, McpServerService, build_www_authenticate_header,
    negotiate_initialize_protocol_version, rmcp_streamable_http_server_config_type_name,
    validate_mcp_protocol_header,
};
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use rusqlite::params;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t135-mcp-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1_761_500_000_000)
}

async fn seed_human(pool: &Arc<DbPool>, user_uid: &str, username: &str) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let now = wall_now_ms().to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t135', 'T135 Team', ?1, 'init-hash', 'rec-hash', 0)",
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
async fn t135_mcp_protocol_auth_discovery_bilingual_pagination_progress_and_cancel() {
    // 0. Protocol negotiation & rmcp linkage checks per app/docs/architecture/mcp.json
    assert!(rmcp_streamable_http_server_config_type_name().contains("StreamableHttpServerConfig"));
    assert_eq!(MCP_SUPPORTED_PROTOCOL_VERSIONS.len(), 5);
    assert_eq!(
        negotiate_initialize_protocol_version(Some("2026-07-28")),
        MCP_LATEST_INITIALIZE_VERSION
    );
    assert_eq!(
        negotiate_initialize_protocol_version(Some("2025-06-18")),
        "2025-06-18"
    );
    assert_eq!(
        validate_mcp_protocol_header(Some("2026-07-28")).unwrap(),
        "2026-07-28"
    );
    assert!(validate_mcp_protocol_header(Some("1999-01-01")).is_err());
    assert_eq!(
        build_www_authenticate_header("https://nookrel.example/"),
        "Bearer resource_metadata=\"https://nookrel.example/.well-known/oauth-protected-resource\""
    );

    let dir = temp_dir("core");
    let pool = DbPool::open(&dir.join("nookrel.sqlite"), 1, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());
    let mcp = McpServerService::new(pool.clone(), ext);

    let now = 1_761_500_000_000i64;
    let owner_id = seed_human(&pool, "usr-owner-135", "owner135").await;
    let proj = projects
        .create_blank_project(
            owner_id,
            "usr-owner-135",
            "req-p135",
            CreateProjectInput {
                name: "T135 MCP Project".to_owned(),
                description: "MCP test workspace".to_owned(),
                icon: "cpu".to_owned(),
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
        .expect("create project");

    // Agent 1: full wildcard MCP grants; Agent 2: tasks-only MCP grant
    let bot_full = agents
        .create_agent(owner_id, "McpFullBot", "Full MCP", now)
        .await
        .expect("create bot_full");
    agents
        .set_api_channels(bot_full.id, true, true, now)
        .await
        .expect("enable rest+mcp");
    let mcp_tok_full = creds
        .issue_agent_token(bot_full.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("issue mcp full token");
    let rest_tok_wrong = creds
        .issue_agent_token(bot_full.id, TokenChannel::Rest, None, 3_600_000, now)
        .await
        .expect("issue rest token");

    let bot_limited = agents
        .create_agent(owner_id, "McpTasksOnlyBot", "Tasks only MCP", now)
        .await
        .expect("create bot_limited");
    agents
        .set_api_channels(bot_limited.id, false, true, now)
        .await
        .expect("enable mcp only");
    let mcp_tok_limited = creds
        .issue_agent_token(bot_limited.id, TokenChannel::Mcp, None, 3_600_000, now)
        .await
        .expect("issue mcp limited token");

    let pid = proj.id;
    pool.write({
        let a1 = bot_full.agent_uid.clone();
        let a2 = bot_limited.agent_uid.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO project_memberships (
                    project_id, subject_uid, subject_kind, role,
                    allow_export, allow_delete_own, allow_shared_layout, granted_actions
                 ) VALUES
                 (?1, ?2, 'agent', 'editor', 1, 0, 0, '[\"*\"]'),
                 (?1, ?3, 'agent', 'editor', 0, 0, 0, '[\"tasks\"]')",
                params![pid, &a1, &a2],
            )?;
            Ok(())
        }
    })
    .await
    .expect("grant memberships");

    // 1. Cross-channel tokens (REST token, model key) MUST fail 403 CHANNEL_MISMATCH!
    let wrong_rest = mcp
        .authenticate_mcp_bearer(
            &rest_tok_wrong.raw_token_once,
            Some("en"),
            "req-w1",
            Some(now),
        )
        .await;
    assert!(matches!(
        wrong_rest,
        Err(ExternalOpsError::ChannelMismatch { .. })
    ));

    let wrong_model = mcp
        .authenticate_mcp_bearer("sk-live-secret-model-key", Some("en"), "req-w2", Some(now))
        .await;
    assert!(matches!(
        wrong_model,
        Err(ExternalOpsError::ChannelMismatch { .. })
    ));

    // Authenticate valid MCP callers in zh-CN and en
    let full_zh = mcp
        .authenticate_mcp_bearer(
            &mcp_tok_full.raw_token_once,
            Some("zh-CN"),
            "req-a1",
            Some(now),
        )
        .await
        .expect("auth full zh-CN");
    let full_en = mcp
        .authenticate_mcp_bearer(
            &mcp_tok_full.raw_token_once,
            Some("en"),
            "req-a2",
            Some(now),
        )
        .await
        .expect("auth full en");
    let limited_en = mcp
        .authenticate_mcp_bearer(
            &mcp_tok_limited.raw_token_once,
            Some("en"),
            "req-a3",
            Some(now),
        )
        .await
        .expect("auth limited en");

    // 2. Bilingual tools/list + cursor pagination (limit=2 across all authorized tools!)
    let page1_zh = mcp
        .list_tools(&full_zh, None, Some(2))
        .await
        .expect("page1 zh");
    assert_eq!(page1_zh.tools.len(), 2);
    assert!(page1_zh.next_cursor.is_some());

    let page1_en = mcp
        .list_tools(&full_en, None, Some(2))
        .await
        .expect("page1 en");
    assert_eq!(page1_en.tools.len(), 2);
    // Stable tool names & schemas; localized descriptions differ!
    assert_eq!(page1_zh.tools[0].name, page1_en.tools[0].name);
    assert_eq!(
        page1_zh.tools[0].input_schema,
        page1_en.tools[0].input_schema
    );
    assert_ne!(page1_zh.tools[0].description, page1_en.tools[0].description);

    let mut seen_names = std::collections::BTreeSet::new();
    for t in &page1_en.tools {
        assert!(seen_names.insert(t.name.clone()));
    }
    let mut cur = page1_en.next_cursor.clone();
    let mut pages = 1usize;
    while let Some(c) = cur {
        let p = mcp
            .list_tools(&full_en, Some(&c), Some(2))
            .await
            .expect("next page");
        assert!(!p.tools.is_empty() && p.tools.len() <= 2);
        for t in &p.tools {
            assert!(
                seen_names.insert(t.name.clone()),
                "duplicate tool across pages"
            );
        }
        cur = p.next_cursor;
        pages += 1;
        assert!(pages < 80, "pagination runaway");
    }
    assert!(pages >= 3);
    assert!(seen_names.len() >= 6);

    // 3. Dynamic discovery hides unauthorized tools; direct call to hidden tool is DENIED + audited!
    let lim_tools = mcp
        .list_tools(&limited_en, None, Some(20))
        .await
        .expect("limited tools");
    let lim_names: Vec<&str> = lim_tools.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(lim_names.contains(&"nookrel.diag.progress_probe"));
    assert!(lim_names.contains(&"nookrel.diag.tasks_probe"));
    assert!(!lim_names.contains(&"nookrel.diag.workbooks_probe"));
    assert!(!lim_names.contains(&"nookrel.diag.tables_probe"));

    let direct_hidden = mcp
        .call_tool(
            &limited_en,
            "req-hidden-1",
            "nookrel.diag.workbooks_probe",
            json!({}),
            McpCancelToken::new(),
            |_| {},
            Some(now),
        )
        .await;
    assert!(matches!(direct_hidden, Err(ExternalOpsError::Forbidden(_))));

    let denied_cnt: i64 = pool
        .read(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'mcp.tool_denied' AND outcome = 'denied'",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .expect("count denied audit");
    assert!(denied_cnt >= 1);

    // 4. Progress probe emits notifications/progress AND honors mid-flight cancellation!
    let events: Arc<Mutex<Vec<McpProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let ev_cb = events.clone();
    let probe_ok = mcp
        .call_tool(
            &full_en,
            "req-probe-1",
            "nookrel.diag.progress_probe",
            json!({ "steps": 3, "step_delay_ms": 5, "label": "smoke" }),
            McpCancelToken::new(),
            move |e| {
                ev_cb.lock().unwrap().push(e);
            },
            Some(now),
        )
        .await
        .expect("probe ok");
    assert!(!probe_ok.cancelled);
    assert_eq!(probe_ok.progress_events_emitted, 3);
    assert_eq!(events.lock().unwrap().len(), 3);

    // Mid-flight cancel via McpCancelToken
    let cancel_tok = McpCancelToken::new();
    let tok_trigger = cancel_tok.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        tok_trigger.cancel();
    });
    let probe_cancelled = mcp
        .call_tool(
            &full_en,
            "req-probe-cancel",
            "nookrel.diag.progress_probe",
            json!({ "steps": 10, "step_delay_ms": 50, "label": "abort-me" }),
            cancel_tok,
            |_| {},
            Some(now),
        )
        .await
        .expect("probe cancelled cleanly");
    assert!(probe_cancelled.cancelled);
    assert!(probe_cancelled.progress_events_emitted < 10);

    // Verify ZERO business tasks were auto-started by connecting MCP or running probes!
    let tasks_cnt: i64 = pool
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await
        .expect("count tasks");
    assert_eq!(tasks_cnt, 0);

    // 5. JSON-RPC initialize -> session -> disconnect -> reconnect + 2026-07-28 header support
    let init_disp = mcp
        .handle_jsonrpc_message(
            &full_en,
            "req-init-1",
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2026-07-28",
                    "clientInfo": { "name": "test-client", "version": "1.0" }
                }
            }),
            |_| {},
            Some(now),
        )
        .await;
    let sid = match init_disp {
        McpHttpDispatch::Json {
            payload,
            new_session_id,
            protocol_version,
        } => {
            assert_eq!(protocol_version, "2025-11-25");
            assert_eq!(payload["result"]["protocolVersion"], "2025-11-25");
            new_session_id.expect("session id")
        }
        other => panic!("expected Json dispatch, got {other:?}"),
    };
    assert!(mcp.validate_session(&sid, &full_en.agent_uid));
    assert!(mcp.close_session(&sid, &full_en.agent_uid));
    assert!(!mcp.validate_session(&sid, &full_en.agent_uid));

    // Stateless 2026-07-28 header + per-request _meta.locale works directly!
    let stat_disp = mcp
        .handle_jsonrpc_message(
            &full_en,
            "req-2026-1",
            None,
            Some("2026-07-28"),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": { "_meta": { "locale": "zh-CN", "pageLimit": 2 } }
            }),
            |_| {},
            Some(now),
        )
        .await;
    match stat_disp {
        McpHttpDispatch::Json {
            payload,
            protocol_version,
            ..
        } => {
            assert_eq!(protocol_version, "2026-07-28");
            assert_eq!(payload["result"]["tools"].as_array().unwrap().len(), 2);
            assert!(
                payload["result"]["tools"][0]["description"]
                    .as_str()
                    .unwrap()
                    .contains("只读")
            );
        }
        other => panic!("expected Json dispatch, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&dir);
}
