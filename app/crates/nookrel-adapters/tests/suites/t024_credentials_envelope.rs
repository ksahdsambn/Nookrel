use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::bootstrap::{BootstrapService, InitRequest};
use nookrel_adapters::credentials::{
    CredentialError, CredentialService, MasterKeyRing, TokenChannel,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::session::SessionService;
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t024-{}-{}-{}",
        label,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn c01_and_c02_agent_tokens_channel_isolation_and_envelope_key_rotation() {
    let dir = temp_dir("c01");
    let db_path = dir.join("cred.db");
    let pool = DbPool::open(&db_path, 1, 16).unwrap();
    let hasher = BoundedArgon2Hasher::single_core_default();
    let sessions = SessionService::new(pool.clone(), true);

    let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("boot-t024"));
    let init = boot
        .initialize(InitRequest {
            request_id: "b1".to_owned(),
            init_token: "boot-t024".to_owned(),
            team_name: "Nookrel".to_owned(),
            admin_username: "owner_t024".to_owned(),
            admin_email: None,
            admin_password: "OwnerPassword#2026".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .unwrap();

    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let ag = agents
        .create_agent(init.admin_user.id, "SyncBot", "Sync records", 1_000)
        .await
        .unwrap();

    let creds = CredentialService::new(pool.clone());

    // 1. Issue independent REST and MCP tokens -> reread shows ONLY fingerprints, never raw secret
    let rest_tok = creds
        .issue_agent_token(ag.id, TokenChannel::Rest, Some("prj-1"), 60_000, 1_000)
        .await
        .unwrap();
    let mcp_tok = creds
        .issue_agent_token(ag.id, TokenChannel::Mcp, Some("prj-1"), 60_000, 1_100)
        .await
        .unwrap();

    let list = creds.list_agent_tokens(ag.id).await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].fingerprint.starts_with("sha256:"));
    assert_ne!(list[0].fingerprint, rest_tok.raw_token_once);

    // Channel switches are OFF by default -> token rejected until channel is explicitly enabled!
    assert_eq!(
        creds
            .verify_agent_token(&rest_tok.raw_token_once, TokenChannel::Rest, 1_900)
            .await,
        Err(CredentialError::TokenRevoked)
    );
    agents
        .set_api_channels(ag.id, true, true, 1_950)
        .await
        .unwrap();

    // Channel isolation: REST token works on REST, REJECTED on MCP!
    assert!(
        creds
            .verify_agent_token(&rest_tok.raw_token_once, TokenChannel::Rest, 2_000)
            .await
            .is_ok()
    );
    assert!(matches!(
        creds
            .verify_agent_token(&rest_tok.raw_token_once, TokenChannel::Mcp, 2_000)
            .await,
        Err(CredentialError::ChannelMismatch { .. })
    ));
    assert!(matches!(
        creds
            .verify_agent_token(&mcp_tok.raw_token_once, TokenChannel::Rest, 2_000)
            .await,
        Err(CredentialError::ChannelMismatch { .. })
    ));

    // Emergency revoke takes effect immediately on BOTH channels!
    assert_eq!(
        creds
            .emergency_revoke_agent(ag.id, &init.admin_user.user_uid, 3_000)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        creds
            .verify_agent_token(&rest_tok.raw_token_once, TokenChannel::Rest, 3_100)
            .await,
        Err(CredentialError::TokenRevoked)
    );
    assert_eq!(
        creds
            .verify_agent_token(&mcp_tok.raw_token_once, TokenChannel::Mcp, 3_100)
            .await,
        Err(CredentialError::TokenRevoked)
    );

    // 2. Envelope encryption with external MasterKeyRing (v1 -> rotate to v2 -> retire v1 -> missing v2 rejected)
    let mut ring = MasterKeyRing::new(1, [0x11u8; 32]);
    let provider_api_secret = "sk-synthetic-provider-secret-9988776655";
    let stored = creds
        .store_provider_secret(&ring, "openai-compatible", provider_api_secret, 4_000)
        .await
        .unwrap();
    assert_eq!(stored.key_version, 1);
    assert_eq!(
        creds
            .decrypt_provider_secret(&ring, &stored.secret_uid)
            .await
            .unwrap(),
        provider_api_secret
    );

    // Add master key v2, rotate all provider secrets, then remove v1 offline!
    ring.add_key(2, [0x22u8; 32], true);
    assert_eq!(
        creds.rotate_provider_secrets(&ring, 5_000).await.unwrap(),
        1
    );
    ring.remove_key(1);
    assert_eq!(
        creds
            .decrypt_provider_secret(&ring, &stored.secret_uid)
            .await
            .unwrap(),
        provider_api_secret
    );

    // Missing required master key v2 -> decrypt refused!
    ring.remove_key(2);
    assert_eq!(
        creds
            .decrypt_provider_secret(&ring, &stored.secret_uid)
            .await,
        Err(CredentialError::MissingMasterKey(2))
    );

    // 3. Raw SQLite database file contains ZERO plaintext copies of tokens or provider secret!
    drop(creds);
    drop(agents);
    drop(boot);
    drop(pool);
    let raw_db_bytes = fs::read(&db_path).unwrap();
    let needle_secret = provider_api_secret.as_bytes();
    let needle_rest = rest_tok.raw_token_once.as_bytes();
    assert!(
        !raw_db_bytes
            .windows(needle_secret.len())
            .any(|w| w == needle_secret),
        "SQLite DB must not contain plaintext provider secret"
    );
    assert!(
        !raw_db_bytes
            .windows(needle_rest.len())
            .any(|w| w == needle_rest),
        "SQLite DB must not contain plaintext agent token"
    );

    let _ = fs::remove_dir_all(&dir);
}
