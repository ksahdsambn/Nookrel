//! T148 End-to-End HTTP Integration Tests.
//!
//! Covers all `/api/v1/admin/backups/**` endpoints:
//! - Strict `root_admin`-only RBAC (403 for ordinary member)
//! - GET/PUT `/api/v1/admin/backups/config`
//! - POST `/api/v1/admin/backups/run` (full + incremental) with independent media replication
//! - POST `/api/v1/admin/backups/{id}/verify`
//! - Pre-publish failure gates (502 BACKUP_REPLICATION_FAILED, 422 BACKUP_VERIFICATION_FAILED)
//! - POST `/api/v1/admin/backups/{id}/offline-export` + `/offline-verify`
//! - POST `/api/v1/admin/backups/prune` (baseline dependency protection)
//! - Append-only `audit_logs` records for all backup operations.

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
                 ) VALUES (?1, ?2, ?3, ?4, 't148-http', '127.0.0.1', 1, ?5, ?5, ?6)",
                (suid, user_id, hash, c, now_ms, now_ms + 3_600_000),
            )?;
            Ok(())
        })
        .await
        .expect("seed session");
    (format!("nookrel_session={raw_token}"), csrf.to_owned())
}

#[tokio::test]
async fn t148_http_admin_backup_chain_replication_offline_export_and_prune() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut root: PathBuf = std::env::temp_dir();
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    root.push(format!("nookrel-t148-web-{suffix}"));
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    let replication_dir = root.join("rep_media");
    let offline_dir = root.join("offline_out");
    std::fs::create_dir_all(&data_dir).expect("mkdir data");
    std::fs::create_dir_all(&backup_dir).expect("mkdir backups");
    std::fs::create_dir_all(&replication_dir).expect("mkdir rep");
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
            Some("init-secret-t148"),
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

    let router = build_router_with_state(
        WebState {
            services: Some(services.clone()),
            ..WebState::default()
        }
        .with_test_fault_injection(true),
    );
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let init = services
        .bootstrap
        .initialize(InitRequest {
            request_id: "req-init-t148".to_owned(),
            init_token: "init-secret-t148".to_owned(),
            team_name: "T148 Team".to_owned(),
            admin_username: "root148".to_owned(),
            admin_email: Some("root@t148.local".to_owned()),
            admin_password: "RootPassword!123".to_owned(),
            visitor_locale: Some("zh-CN".to_owned()),
        })
        .await
        .expect("bootstrap");
    let root_id = init.admin_user.id;
    let root_uid = init.admin_user.user_uid;
    let now_ms = OffsetDateTime::now_utc().unix_timestamp() * 1000;

    // Seed an ordinary member to verify 403 RBAC isolation
    let member_id: i64 = services
        .pool
        .write({
            let now_s = now_ms.to_string();
            move |conn| {
                conn.execute(
                    "INSERT INTO users (
                        user_uid, username_raw, username_norm, email_raw, email_norm,
                        password_hash, locale, account_kind, status, created_at, updated_at
                     ) VALUES ('usr-mem-http-148', 'mem148', 'mem148', NULL, NULL, 'pw', 'en', 'human', 'active', ?1, ?1)",
                    (&now_s,),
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
        "sess-root-148",
        "tok-root-148",
        "csrf-root-148",
        now_ms,
    )
    .await;
    let (mem_cookie, mem_csrf) = seed_session(
        &services,
        member_id,
        "sess-mem-148",
        "tok-mem-148",
        "csrf-mem-148",
        now_ms,
    )
    .await;

    // Seed project + immutable file blob
    let proj = services
        .projects
        .create_blank_project(
            root_id,
            &root_uid,
            "req-proj-http-148",
            CreateProjectInput {
                name: "HTTP Backup Project".to_owned(),
                description: "HTTP backup verification".to_owned(),
                icon: "database".to_owned(),
                color: "#1d4ed8".to_owned(),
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
    let _f1 = services
        .file_store
        .store_stream_with_failpoint(
            &root_uid,
            &proj.project_uid,
            None,
            "spec.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"Nookrel T148 HTTP backup sample file payload".to_vec()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store file");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    // 1. Ordinary member MUST receive 403 FORBIDDEN
    let mem_list = client
        .get(format!("{origin}/api/v1/admin/backups"))
        .header("Cookie", &mem_cookie)
        .send()
        .await
        .expect("member list");
    assert_eq!(mem_list.status().as_u16(), 403);
    let mem_list_body = resp_json(mem_list).await;
    assert_eq!(mem_list_body["code"], "FORBIDDEN");

    let mem_run = client
        .post(format!("{origin}/api/v1/admin/backups/run"))
        .header("Cookie", &mem_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &mem_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"kind": "full"}).to_string())
        .send()
        .await
        .expect("member run");
    assert_eq!(mem_run.status().as_u16(), 403);

    // 2. PUT & GET /api/v1/admin/backups/config
    let put_cfg = client
        .put(format!("{origin}/api/v1/admin/backups/config"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "backup_dir": backup_dir.to_string_lossy(),
                "replication_target_dir": replication_dir.to_string_lossy(),
                "offline_export_dir": offline_dir.to_string_lossy(),
                "retention_days": 14,
                "require_replication": true
            })
            .to_string(),
        )
        .send()
        .await
        .expect("put config");
    assert_eq!(put_cfg.status().as_u16(), 200);
    let cfg_body = resp_json(put_cfg).await;
    assert_eq!(cfg_body["retention_days"], 14);
    assert_eq!(cfg_body["require_replication"], true);

    let get_cfg = client
        .get(format!("{origin}/api/v1/admin/backups/config"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("get config");
    assert_eq!(get_cfg.status().as_u16(), 200);
    let get_cfg_body = resp_json(get_cfg).await;
    assert_eq!(get_cfg_body["retention_days"], 14);

    // 3. POST /api/v1/admin/backups/run (full) -> 201
    let full_resp = client
        .post(format!("{origin}/api/v1/admin/backups/run"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"kind": "full", "now_ms": now_ms + 1_000}).to_string())
        .send()
        .await
        .expect("run full");
    assert_eq!(full_resp.status().as_u16(), 201);
    let full_body = resp_json(full_resp).await;
    let full_id = full_body["backup_id"].as_str().expect("full id").to_owned();
    assert_eq!(full_body["kind"], "full");
    assert_eq!(full_body["status"], "published");
    assert_eq!(full_body["replication_verified"], true);

    // 4. POST /api/v1/admin/backups/{id}/verify -> 200 ok=true
    let ver_full = client
        .post(format!("{origin}/api/v1/admin/backups/{full_id}/verify"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .send()
        .await
        .expect("verify full");
    assert_eq!(ver_full.status().as_u16(), 200);
    let ver_full_body = resp_json(ver_full).await;
    assert_eq!(ver_full_body["ok"], true);
    assert_eq!(ver_full_body["replication_verified"], true);

    // 5. POST /api/v1/admin/backups/run (incremental) -> 201
    let inc_resp = client
        .post(format!("{origin}/api/v1/admin/backups/run"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"kind": "incremental", "now_ms": now_ms + 2_000}).to_string())
        .send()
        .await
        .expect("run inc");
    assert_eq!(inc_resp.status().as_u16(), 201);
    let inc_body = resp_json(inc_resp).await;
    let inc_id = inc_body["backup_id"].as_str().expect("inc id").to_owned();
    assert_eq!(inc_body["baseline_id"], full_id);
    assert_eq!(inc_body["parent_id"], full_id);

    // 6. Pre-publish failure gates: fail_replication -> 502, corrupt_first_block -> 422
    let rep_fail = client
        .post(format!("{origin}/api/v1/admin/backups/run"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "kind": "incremental",
                "fault_injection": "fail_replication",
                "now_ms": now_ms + 3_000
            })
            .to_string(),
        )
        .send()
        .await
        .expect("run rep fail");
    assert_eq!(rep_fail.status().as_u16(), 502);
    let rep_fail_body = resp_json(rep_fail).await;
    assert_eq!(rep_fail_body["code"], "BACKUP_REPLICATION_FAILED");

    let blk_fail = client
        .post(format!("{origin}/api/v1/admin/backups/run"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(
            json!({
                "kind": "incremental",
                "fault_injection": "corrupt_first_block",
                "now_ms": now_ms + 4_000
            })
            .to_string(),
        )
        .send()
        .await
        .expect("run blk fail");
    assert_eq!(blk_fail.status().as_u16(), 422);
    let blk_fail_body = resp_json(blk_fail).await;
    assert_eq!(blk_fail_body["code"], "BACKUP_VERIFICATION_FAILED");

    // GET /api/v1/admin/backups confirms latest published is STILL inc_id and failed_count == 2
    let list_resp = client
        .get(format!("{origin}/api/v1/admin/backups"))
        .header("Cookie", &root_cookie)
        .send()
        .await
        .expect("list backups");
    assert_eq!(list_resp.status().as_u16(), 200);
    let list_body = resp_json(list_resp).await;
    assert_eq!(list_body["chain_status"]["published_count"], 2);
    assert_eq!(list_body["chain_status"]["failed_count"], 2);
    assert_eq!(list_body["chain_status"]["latest_published_id"], inc_id);

    // 7. POST /api/v1/admin/backups/{inc_id}/offline-export -> 201 + /offline-verify -> 200
    let exp_resp = client
        .post(format!(
            "{origin}/api/v1/admin/backups/{inc_id}/offline-export"
        ))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"now_ms": now_ms + 5_000}).to_string())
        .send()
        .await
        .expect("offline export");
    assert_eq!(exp_resp.status().as_u16(), 201);
    let exp_body = resp_json(exp_resp).await;
    let export_id = exp_body["export_id"]
        .as_str()
        .expect("export_id")
        .to_owned();
    assert_eq!(exp_body["manifest"]["key_material_embedded"], false);

    let off_ver = client
        .post(format!("{origin}/api/v1/admin/backups/offline-verify"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"export_id": export_id}).to_string())
        .send()
        .await
        .expect("offline verify");
    assert_eq!(off_ver.status().as_u16(), 200);
    let off_ver_body = resp_json(off_ver).await;
    assert_eq!(off_ver_body["ok"], true);
    assert_eq!(off_ver_body["verified_blobs"], 1);

    // 8. POST /api/v1/admin/backups/prune with expired baseline + unexpired incremental
    let prune_ts = now_ms + 20 * 24 * 60 * 60 * 1_000;
    services
        .pool
        .write({
            let fid = full_id.clone();
            let iid = inc_id.clone();
            move |conn| {
                conn.execute(
                    "UPDATE backup_recovery_points SET expires_at_ms = ?1 WHERE backup_id = ?2",
                    (prune_ts - 5_000, fid),
                )?;
                conn.execute(
                    "UPDATE backup_recovery_points SET expires_at_ms = ?1 WHERE backup_id = ?2",
                    (prune_ts + 86_400_000, iid),
                )?;
                Ok(())
            }
        })
        .await
        .expect("update expiry");

    let prune_resp = client
        .post(format!("{origin}/api/v1/admin/backups/prune"))
        .header("Cookie", &root_cookie)
        .header("Origin", &origin)
        .header("X-CSRF-Token", &root_csrf)
        .header("Content-Type", "application/json")
        .body(json!({"now_ms": prune_ts}).to_string())
        .send()
        .await
        .expect("prune");
    assert_eq!(prune_resp.status().as_u16(), 200);
    let prune_body = resp_json(prune_resp).await;
    assert_eq!(prune_body["pruned_ids"], json!([]));
    assert_eq!(prune_body["protected_baseline_ids"], json!([full_id]));

    // 9. Confirm append-only audit_logs recorded backup actions
    let audit_actions: Vec<String> = services
        .pool
        .read(|conn| {
            let mut stmt = conn
                .prepare("SELECT DISTINCT action FROM audit_logs WHERE action LIKE 'backup.%'")?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
        .expect("read audit_logs");
    for expected in [
        "backup.config_updated",
        "backup.published",
        "backup.run_failed",
        "backup.offline_export",
        "backup.pruned",
    ] {
        assert!(
            audit_actions.iter().any(|a| a == expected),
            "expected audit action '{expected}' in {audit_actions:?}"
        );
    }

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&root);
}
