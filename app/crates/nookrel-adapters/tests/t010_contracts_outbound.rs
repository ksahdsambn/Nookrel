use nookrel_adapters::db::{MIGRATIONS, configure_connection, run_migrations};
use nookrel_adapters::idempotency::{
    IdempotentOutcome, execute_idempotent, list_kv_cursor_page, update_kv_checked,
};
use nookrel_adapters::outbound::{
    ApprovedTarget, OutboundError, OutboundPolicy, validate_outbound_target,
    validate_redirect_chain,
};
use nookrel_contracts::Locale;
use nookrel_contracts::api::{
    ApiErrorResponse, ErrorCode, resolve_locale, validate_idempotency_key, validate_page_limit,
};
use rusqlite::Connection;
use std::net::{IpAddr, Ipv4Addr};

#[test]
fn c01_bilingual_error_formatting_and_validation() {
    assert_eq!(resolve_locale(Some("en"), Some(Locale::ZhCn)), Locale::En);
    assert_eq!(resolve_locale(Some("fr"), Some(Locale::En)), Locale::En);
    assert_eq!(resolve_locale(Some("fr"), None), Locale::ZhCn);
    assert_eq!(resolve_locale(None, None), Locale::ZhCn);

    let req_id = nookrel_contracts::HealthSnapshot::ok_now().request_id;
    let zh = ApiErrorResponse::build(
        Locale::ZhCn,
        ErrorCode::VersionConflict,
        "common.version.conflict",
        req_id,
        Some(7),
    );
    let en = ApiErrorResponse::build(
        Locale::En,
        ErrorCode::VersionConflict,
        "common.version.conflict",
        req_id,
        Some(7),
    );
    // Error code, message_id, retryable, current_version stay invariant across languages
    assert_eq!(zh.code, en.code);
    assert_eq!(zh.message_id, en.message_id);
    assert_eq!(zh.retryable, en.retryable);
    assert_eq!(zh.current_version, Some(7));
    assert_ne!(zh.message, en.message);

    assert!(validate_page_limit(0).is_err());
    assert!(validate_page_limit(101).is_err());
    assert_eq!(validate_page_limit(25), Ok(25));
    assert!(validate_idempotency_key("").is_err());
    assert!(validate_idempotency_key("has space").is_err());
    assert_eq!(validate_idempotency_key("idem-key-001"), Ok("idem-key-001"));
}

#[test]
fn c02_idempotency_cursor_pagination_and_version_conflict() {
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn, false).unwrap();
    run_migrations(&mut conn, MIGRATIONS, None).unwrap();

    conn.execute(
        "INSERT INTO instances (instance_uid, created_at) VALUES ('i1', '2026-12-13T00:00:00Z')",
        [],
    )
    .unwrap();
    let inst_id: i64 = conn
        .query_row(
            "SELECT id FROM instances WHERE instance_uid='i1'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    // 1. Idempotency: first executes, duplicate replays without executing action, different hash conflicts, expired re-executes
    let mut executions = 0usize;
    let r1 = execute_idempotent(&mut conn, "kv.create", "k-1", "hash-a", 1000, 60, |tx| {
        executions += 1;
        tx.execute(
            "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at) VALUES (?1, 'item-0', 'v0', '2026-12-13T00:00:00Z')",
            [inst_id],
        )?;
        Ok("{\"created\":\"item-0\"}".to_owned())
    })
    .unwrap();
    assert_eq!(
        r1,
        IdempotentOutcome::Executed("{\"created\":\"item-0\"}".to_owned())
    );
    assert_eq!(executions, 1);

    let r2 = execute_idempotent(&mut conn, "kv.create", "k-1", "hash-a", 1010, 60, |_tx| {
        executions += 1;
        Ok("should-not-run".to_owned())
    })
    .unwrap();
    assert_eq!(
        r2,
        IdempotentOutcome::Replayed("{\"created\":\"item-0\"}".to_owned())
    );
    assert_eq!(executions, 1);

    let r_conflict = execute_idempotent(
        &mut conn,
        "kv.create",
        "k-1",
        "hash-DIFFERENT",
        1020,
        60,
        |_tx| {
            executions += 1;
            Ok("no".to_owned())
        },
    )
    .unwrap();
    assert_eq!(r_conflict, IdempotentOutcome::Conflict);
    assert_eq!(executions, 1);

    // After TTL expires (1060 <= 1100), key can be re-executed cleanly
    let r_exp = execute_idempotent(&mut conn, "kv.create", "k-1", "hash-b", 1100, 60, |_tx| {
        executions += 1;
        Ok("{\"re\":\"ok\"}".to_owned())
    })
    .unwrap();
    assert_eq!(
        r_exp,
        IdempotentOutcome::Executed("{\"re\":\"ok\"}".to_owned())
    );
    assert_eq!(executions, 2);

    // 2. Version conflict: expected 1 succeeds (-> 2), stale expected 1 returns VersionConflict(Some(2))
    assert_eq!(
        update_kv_checked(&mut conn, "item-0", "v1", 1).unwrap(),
        Ok(2)
    );
    assert_eq!(
        update_kv_checked(&mut conn, "item-0", "stale", 1).unwrap(),
        Err((ErrorCode::VersionConflict, Some(2)))
    );

    // 3. Cursor pagination across 25 items with page size 7 -> 7+7+7+4 = 25, zero skips, zero duplicates
    for i in 1..25 {
        conn.execute(
            "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at) VALUES (?1, ?2, 'v', '2026-12-13T00:00:00Z')",
            rusqlite::params![inst_id, format!("item-{i}")],
        )
        .unwrap();
    }
    let mut seen_ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = list_kv_cursor_page(&conn, cursor, 7).unwrap().unwrap();
        for item in &page.items {
            seen_ids.push(item.id);
        }
        if !page.has_more {
            assert_eq!(page.next_cursor, None);
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(seen_ids.len(), 25);
    seen_ids.dedup();
    assert_eq!(seen_ids.len(), 25);
}

#[test]
fn c03_default_deny_outbound_and_redirect_ssrf_guard() {
    let default_policy = OutboundPolicy::default_deny();
    let public_ip: IpAddr = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    let loopback: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
    let metadata: IpAddr = IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254));
    let rfc1918: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 12));

    // Default deny blocks everything
    assert!(matches!(
        validate_outbound_target("https://api.example.com/v1", &[public_ip], &default_policy),
        Err(OutboundError::TargetNotApproved { .. })
    ));

    let policy = OutboundPolicy {
        approved_targets: vec![
            ApprovedTarget {
                host: "api.example.com".to_owned(),
                port: 443,
                allow_http: false,
                allow_private_ip: false,
            },
            ApprovedTarget {
                host: "llm.internal.local".to_owned(),
                port: 8443,
                allow_http: false,
                allow_private_ip: true,
            },
        ],
        max_redirects: 2,
    };

    // Approved public HTTPS succeeds
    assert!(validate_outbound_target("https://api.example.com/v1", &[public_ip], &policy).is_ok());
    // Plain HTTP to HTTPS-only approved host rejected
    assert!(matches!(
        validate_outbound_target("http://api.example.com:443/v1", &[public_ip], &policy),
        Err(OutboundError::DisallowedScheme(_))
    ));
    // Private IP on public-only approved target rejected
    assert!(matches!(
        validate_outbound_target("https://api.example.com/v1", &[loopback], &policy),
        Err(OutboundError::PrivateIpForbidden(_))
    ));
    // Approved private target allows RFC1918, but ALWAYS blocks cloud metadata 169.254.169.254
    assert!(
        validate_outbound_target("https://llm.internal.local:8443/v1", &[rfc1918], &policy).is_ok()
    );
    assert!(matches!(
        validate_outbound_target("https://llm.internal.local:8443/v1", &[metadata], &policy),
        Err(OutboundError::MetadataEndpointForbidden(_))
    ));
    // Redirect from approved target to unapproved/private target is blocked
    assert!(matches!(
        validate_redirect_chain(
            &[
                ("https://api.example.com/hook", &[public_ip]),
                ("https://evil.other.test/steal", &[public_ip]),
            ],
            &policy
        ),
        Err(OutboundError::TargetNotApproved { .. })
    ));
}
