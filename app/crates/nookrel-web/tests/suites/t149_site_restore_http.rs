//! T149 End-to-End HTTP Integration Tests.
//!
//! Covers `/api/v1/admin/backups/{id}/restore-drill`, `/restore-execute`,
//! `/restore/status`, `/restore/owner-recover`, `/restore/verify-account`,
//! `/restore/confirm-outbound`, and `/restore/exit-quarantine` including
//! strict 403 RBAC for ordinary members, immediate 401 session invalidation
//! after restore, invalid vs valid owner recovery, pre-restore backup
//! verification, and post-restore quarantine management.

use nookrel_adapters::bootstrap::InitRequest;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::external_ops::RateLimitConfig;
use nookrel_adapters::file_store::FailPoint;
use nookrel_adapters::projects::CreateProjectInput;
use nookrel_domain::sha256_b64url;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

async fn resp_json(resp: reqwest::Response) -> Value {
    let txt = resp.text().await.expect("read response text");
    serde_json::from_str(&txt).unwrap_or_else(|e| panic!("invalid JSON ({e}): {txt}"))
}

fn extract_cookie_pair(resp: &reqwest::Response) -> Option<String> {
    resp.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|raw| {
            let pair = raw.split(';').next()?.trim();
            if pair.starts_with("nookrel_session=") {
                Some(pair.to_owned())
            } else {
                None
            }
        })
}

async fn seed_session(
    services: &AppServices,
    user_id: i64,
    session_uid: &str,
    raw_token: &str,
    csrf: &str,
    now_ms: i64,
) -> (String, String) {
    let hash = sha256_b64url(raw_token.as_bytes());
    let suid = session_uid.to_owned();
    let c = csrf.to_owned();
    services
        .pool
        .write(move |conn| {
            conn.execute(
                "INSERT INTO sessions (
                    session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                    auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 't149-http', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t149_http_isolated_drill_full_site_restore_owner_recovery_and_quarantine() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut root: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    root.push(format!("nookrel-t149-web-{suffix}"));
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    let offline_dir = root.join("offline");
    std::fs::create_dir_all(&data_dir).expect("mkdir data");
    std::fs::create_dir_all(&backup_dir).expect("mkdir backups");
    std::fs::create_dir_all(&offline_dir).expect("mkdir offline");

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 64).expect("open db pool");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    let origin = format!("http://{addr}");

    let services = Arc::new(
        AppServices::new(
            pool,
            &data_dir,
            Some("init-secret-t149"),
            false,
            Some(origin.clone()),
            None,
        )
        .await
        .expect("init services")
        .with_external_rate_limit(RateLimitConfig {
            max_requests: 300,
            window_secs: 60,
        }),
    );

    let router = build_router_with_state(WebState {
        services: Some(services.clone()),
        ..WebState::default().with_test_fault_injection(true)
    });
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t149".to_owned(),
            init_token: "init-secret-t149".to_owned(),
            team_name: "T149 Team".to_owned(),
            admin_username: "root149".to_owned(),
            admin_email: Some("root@t149.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    // Seed an ordinary member
    let mem_pw = services
        .hasher
        .hash_password("MemberOldPass!123")
        .await
        .expect("hash member pw");
    let member_id: i64 = services
        .pool
        .write({
            let now_s = now_ms.to_string();
            move |conn| {
                conn.execute(
                    "INSERT INTO users (
                        user_uid, username_raw, username_norm, email_raw, email_norm,
                        password_hash, locale, account_kind, status, created_at, updated_at
                     ) VALUES ('usr-mem-http-149', 'mem149', 'mem149', NULL, NULL, ?1, 'en', 'human', 'active', ?2, ?2)",
                    (mem_pw, &now_s),
                )?;
                let uid = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                     VALUES (?1, 1, 'member', 0, ?2)",
                    (uid, &now_s),
                )?;
                Ok(uid)
            }
        })
        .await
        .expect("seed member");

    let (root_cookie, root_csrf) = seed_session(
        &services,
        root_id,
        "sess-root-149",
        "tok-root-149",
        "csrf-root-149",
        now_ms,
    )
    .await;
    let (mem_cookie, mem_csrf) = seed_session(
        &services,
        member_id,
        "sess-mem-149",
        "tok-mem-149",
        "csrf-mem-149",
        now_ms,
    )
    .await;

    // Seed project, file attachment, enabled AI model, webhook, and automation rule
    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-http-149",
            CreateProjectInput {
                name: "HTTP Restore Project".to_owned(),
                description: "HTTP restore test".to_owned(),
                icon: "shield".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .expect("create project");
    let _f = services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &proj.project_uid,
            None,
            "handbook.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"T149 HTTP restore attachment payload".to_vec()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store attachment");

    services
        .pool
        .write({
            let pid = proj.id;
            let puid = proj.project_uid.clone();
            let ruid = root_uid.clone();
            move |conn| {
                conn.execute(
                    "INSERT INTO ai_models (model_uid, name, adapter_kind, base_url, model_id, secret_uid, key_fingerprint, enabled, created_by_uid, created_at_ms, updated_at_ms)
                     VALUES ('mdl-http-149', 'HTTP Model', 'openai_compatible', 'https://api.example.test/v1', 'gpt-http', 'sec-h149', 'fp-h149', 1, ?1, ?2, ?2)",
                    (&ruid, now_ms),
                )?;
                conn.execute(
                    "INSERT INTO webhook_subscriptions (webhook_uid, project_uid, name, target_url, signing_secret_uid, secret_fingerprint, secret_prefix, enabled, created_by_uid, created_at_ms, updated_at_ms)
                     VALUES ('wh-http-149', ?1, 'HTTP Webhook', 'https://hooks.example.test/h149', 'wsec-h149', 'wfp-h149', 'nkwh_', 1, ?2, ?3, ?3)",
                    (&puid, &ruid, now_ms),
                )?;
                conn.execute(
                    "INSERT INTO automation_rules (rule_uid, project_id, project_uid, name, enabled, trigger_type, action_type, executor_uid, created_by_uid, created_at_ms, updated_at_ms)
                     VALUES ('auto-http-149', ?1, ?2, 'HTTP Automation', 1, 'task_changed', 'notify', ?3, ?3, ?4, ?4)",
                    (pid, &puid, &ruid, now_ms),
                )?;
                Ok(())
            }
        })
        .await
        .expect("seed outbound resources");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("http client");

    // 1. Configure backup dirs & run FULL backup
    let cfg_res = client
        .put(format!("{origin}/api/v1/admin/backups/config"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "backup_dir": backup_dir.to_string_lossy(),
                "replication_target_dir": "",
                "offline_export_dir": offline_dir.to_string_lossy(),
                "retention_days": 30,
                "require_replication": false
            })
            .to_string(),
        )
        .send()
        .await
        .expect("put config");
    assert_eq!(cfg_res.status().as_u16(), 200);

    let full_res = client
        .post(format!("{origin}/api/v1/admin/backups/run"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"kind": "full", "now_ms": now_ms + 1_000}).to_string())
        .send()
        .await
        .expect("run full");
    assert_eq!(full_res.status().as_u16(), 201);
    let full_body = resp_json(full_res).await;
    let backup_id = full_body["backup_id"]
        .as_str()
        .expect("backup_id")
        .to_owned();

    // 2. Ordinary member MUST receive 403 on restore endpoints!
    let mem_status = client
        .get(format!("{origin}/api/v1/admin/backups/restore/status"))
        .header("Cookie", &mem_cookie)
        .send()
        .await
        .expect("member restore status");
    assert_eq!(mem_status.status().as_u16(), 403);

    let mem_drill = client
        .post(format!(
            "{origin}/api/v1/admin/backups/{backup_id}/restore-drill"
        ))
        .header("Cookie", &mem_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &mem_csrf)
        .send()
        .await
        .expect("member drill");
    assert_eq!(mem_drill.status().as_u16(), 403);

    // 3. POST /api/v1/admin/backups/{id}/restore-drill -> 200
    let drill_res = client
        .post(format!(
            "{origin}/api/v1/admin/backups/{backup_id}/restore-drill"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("run drill");
    assert_eq!(drill_res.status().as_u16(), 200);
    let drill_body = resp_json(drill_res).await;
    assert_eq!(drill_body["ok"], true);
    assert!(drill_body["members_checked"].as_u64().unwrap_or(0) >= 2);
    assert!(drill_body["attachments_checked"].as_u64().unwrap_or(0) >= 1);

    // 4. POST /api/v1/admin/backups/{id}/restore-execute -> 200
    let exec_res = client
        .post(format!(
            "{origin}/api/v1/admin/backups/{backup_id}/restore-execute"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"confirm_phrase": "RESTORE", "now_ms": now_ms + 3_000}).to_string())
        .send()
        .await
        .expect("execute restore");
    assert_eq!(exec_res.status().as_u16(), 200);
    let exec_body = resp_json(exec_res).await;
    assert_eq!(exec_body["ok"], true);
    assert_eq!(exec_body["quarantine_active"], true);
    assert_eq!(exec_body["fts_rebuilt"], true);
    let prev_gen = exec_body["previous_auth_generation"].as_i64().unwrap_or(0);
    let new_gen = exec_body["new_auth_generation"].as_i64().unwrap_or(0);
    assert!(new_gen > prev_gen);
    let pre_backup_id = exec_body["pre_restore_backup_id"]
        .as_str()
        .expect("pre_restore_backup_id")
        .to_owned();
    let recovery_code = exec_body["owner_recovery_code"]
        .as_str()
        .expect("owner_recovery_code")
        .to_owned();

    // 5. Old owner session MUST immediately be rejected with 401!
    let stale_req = client
        .get(format!("{origin}/api/v1/admin/backups/restore/status"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("stale session check");
    assert_eq!(stale_req.status().as_u16(), 401);

    // 6. Owner recovery: invalid code -> 401; valid code -> 200 + fresh session cookie!
    let bad_rec = client
        .post(format!(
            "{origin}/api/v1/admin/backups/restore/owner-recover"
        ))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "username_or_email": "root149",
                "recovery_code": "nkr_rec_invalid"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("bad owner recover");
    assert_eq!(bad_rec.status().as_u16(), 401);

    let ok_rec = client
        .post(format!(
            "{origin}/api/v1/admin/backups/restore/owner-recover"
        ))
        .header("Content-Type", "application/json")
        .body(
            json!({
                "username_or_email": "root149",
                "recovery_code": recovery_code
            })
            .to_string(),
        )
        .send()
        .await
        .expect("valid owner recover");
    assert_eq!(ok_rec.status().as_u16(), 200);
    let new_cookie = extract_cookie_pair(&ok_rec).expect("fresh Set-Cookie header");
    let rec_body = resp_json(ok_rec).await;
    assert_eq!(rec_body["ok"], true);
    assert_eq!(rec_body["auth_generation"], new_gen);
    assert_eq!(rec_body["quarantine_active"], true);
    let new_csrf = rec_body["csrf_token"]
        .as_str()
        .expect("csrf_token")
        .to_owned();

    // 7. GET /api/v1/admin/backups/restore/status with recovered owner session
    let st_res = client
        .get(format!("{origin}/api/v1/admin/backups/restore/status"))
        .header("Cookie", &new_cookie)
        .send()
        .await
        .expect("restore status");
    assert_eq!(st_res.status().as_u16(), 200);
    let st_body = resp_json(st_res).await;
    assert_eq!(st_body["quarantine_active"], true);
    assert_eq!(st_body["owner_recovered"], true);
    assert_eq!(st_body["pre_restore_backup_id"], pre_backup_id);
    assert_eq!(st_body["auth_generation"], new_gen);
    assert_eq!(
        st_body["paused_outbound"]["models"]
            .as_array()
            .map_or(0, Vec::len),
        1
    );
    assert_eq!(
        st_body["paused_outbound"]["webhooks"]
            .as_array()
            .map_or(0, Vec::len),
        1
    );
    assert_eq!(
        st_body["paused_outbound"]["automations"]
            .as_array()
            .map_or(0, Vec::len),
        1
    );

    // Verify pre-restore backup is immediately verifiable!
    let ver_pre = client
        .post(format!(
            "{origin}/api/v1/admin/backups/{pre_backup_id}/verify"
        ))
        .header("Cookie", &new_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &new_csrf)
        .send()
        .await
        .expect("verify pre-restore backup");
    assert_eq!(ver_pre.status().as_u16(), 200);
    let ver_pre_body = resp_json(ver_pre).await;
    assert_eq!(ver_pre_body["ok"], true);

    // 8. Verify disabled member account + confirm outbound items + exit quarantine
    let ver_acc = client
        .post(format!(
            "{origin}/api/v1/admin/backups/restore/verify-account"
        ))
        .header("Cookie", &new_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &new_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "user_id": member_id,
                "new_temporary_password": "TempPassword!789"
            })
            .to_string(),
        )
        .send()
        .await
        .expect("verify account");
    assert_eq!(ver_acc.status().as_u16(), 200);
    let ver_acc_body = resp_json(ver_acc).await;
    assert_eq!(ver_acc_body["verified"], true);

    for (kind, id) in [
        ("models", "mdl-http-149"),
        ("webhooks", "wh-http-149"),
        ("automations", "auto-http-149"),
    ] {
        let conf = client
            .post(format!(
                "{origin}/api/v1/admin/backups/restore/confirm-outbound"
            ))
            .header("Cookie", &new_cookie)
            .header("Origin", &origin)
            .header("X-CSRF-Token", &new_csrf)
            .header("Content-Type", "application/json")
            .body(json!({"kind": kind, "id": id}).to_string())
            .send()
            .await
            .expect("confirm outbound");
        assert_eq!(conf.status().as_u16(), 200);
        let conf_body = resp_json(conf).await;
        assert_eq!(conf_body["confirmed"], true);
    }

    let exit_res = client
        .post(format!(
            "{origin}/api/v1/admin/backups/restore/exit-quarantine"
        ))
        .header("Cookie", &new_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &new_csrf)
        .send()
        .await
        .expect("exit quarantine");
    assert_eq!(exit_res.status().as_u16(), 200);
    let exit_body = resp_json(exit_res).await;
    assert_eq!(exit_body["quarantine_active"], false);

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&root);
}
