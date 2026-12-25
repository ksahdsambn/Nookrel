//! Integration tests for T050: Real MIME detection, size & decompression bomb budgets,
//! isolated preview CSP, HTML/SVG/XML sanitization (scripts & external refs blocked),
//! and separated storage_status vs parse_status keeping immutable originals verifiable.

use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_security::{
    FileBudget, FileSecurityError, ISOLATED_PREVIEW_CSP, inspect_and_sanitize,
};
use nookrel_adapters::file_store::{FailPoint, FileStore};
use rusqlite::params;
use std::io::{Cursor, Write};
use time::OffsetDateTime;

#[tokio::test]
async fn t050_wrong_ext_corrupt_encrypted_external_ref_bomb_and_verifiable_originals() {
    let dir = std::env::temp_dir().join(format!(
        "nk-t050-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = DbPool::open(&dir.join("t050.db"), 2, 16).unwrap();
    let store = FileStore::new(pool.clone(), &dir);
    let now = 1_760_000_000_000_i64;

    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_sec', 'sec', 'sec', 'h', '2026-01-01', '2026-01-01')",
            [],
        )?;
        let uid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_sec', 'Sec Proj', ?1, ?2)",
            params![uid, now],
        )?;
        let pid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role)
             VALUES (?1, 'usr_sec', 'human', 'project_admin')",
            params![pid],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    let budget = FileBudget {
        max_file_bytes: 1024 * 1024,
        max_zip_entries: 5,
        max_zip_uncompressed_bytes: 64 * 1024,
        max_zip_ratio: 20.0,
    };

    // 1. Wrong extension: fake.png containing HTML+script
    let fake_png = b"<html><body><script>alert(1)</script></body></html>";
    let rep1 = inspect_and_sanitize("fake.png", "image/png", fake_png, &budget).unwrap();
    assert_eq!(rep1.detected_mime, "text/html");
    assert!(rep1.extension_mismatch);
    assert_eq!(rep1.storage_status, "stored");
    assert_eq!(rep1.parse_status, "failed");
    assert!(rep1.parse_error_reason.contains("extension_mime_mismatch"));

    let stored1 = store
        .store_stream_with_failpoint(
            "usr_sec",
            "prj_sec",
            None,
            "fake.png",
            "image/png",
            &rep1.detected_mime,
            &rep1.storage_status,
            &rep1.parse_status,
            &rep1.parse_error_reason,
            "{}",
            &fake_png[..],
            now,
            FailPoint::None,
        )
        .await
        .unwrap();
    assert_eq!(stored1.storage_status, "stored");
    assert_eq!(stored1.parse_status, "failed");
    assert!(
        store
            .verify_blob_integrity(&stored1.blake3_hex, &stored1.sha256_hex)
            .unwrap()
    );

    // 2. Corrupt truncated PNG (missing IEND)
    let corrupt_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRbroken";
    let rep2 = inspect_and_sanitize("broken.png", "image/png", corrupt_png, &budget).unwrap();
    assert_eq!(rep2.storage_status, "stored");
    assert_eq!(rep2.parse_status, "failed");
    assert_eq!(rep2.parse_error_reason, "corrupt_png_missing_iend");

    // 3. Encrypted PDF
    let enc_pdf = b"%PDF-1.7\n1 0 obj << /Encrypt 2 0 R >> endobj\n%%EOF";
    let rep3 = inspect_and_sanitize("secret.pdf", "application/pdf", enc_pdf, &budget).unwrap();
    assert_eq!(rep3.storage_status, "stored");
    assert_eq!(rep3.parse_status, "encrypted");
    assert_eq!(rep3.parse_error_reason, "encrypted_pdf_cannot_parse");
    let stored3 = store
        .store_stream_with_failpoint(
            "usr_sec",
            "prj_sec",
            None,
            "secret.pdf",
            "application/pdf",
            &rep3.detected_mime,
            &rep3.storage_status,
            &rep3.parse_status,
            &rep3.parse_error_reason,
            "{}",
            &enc_pdf[..],
            now + 1000,
            FailPoint::None,
        )
        .await
        .unwrap();
    assert!(
        store
            .verify_blob_integrity(&stored3.blake3_hex, &stored3.sha256_hex)
            .unwrap()
    );

    // 4. SVG with script, onload, XXE entity, and external https:// image ref -> sanitized + isolated CSP
    let evil_svg = br#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY xxe SYSTEM "http://169.254.169.254/">]><svg onload="alert(1)"><script>fetch('https://evil.example')</script><image href="https://tracker.example/p.png"/></svg>"#;
    let rep4 = inspect_and_sanitize("diagram.svg", "image/svg+xml", evil_svg, &budget).unwrap();
    assert_eq!(rep4.parse_status, "ok");
    assert_eq!(rep4.isolated_csp, ISOLATED_PREVIEW_CSP);
    assert!(rep4.active_scripts_stripped >= 2);
    assert!(rep4.external_refs_blocked >= 2);
    let safe_svg = rep4.sanitized_preview.unwrap();
    assert!(!safe_svg.to_ascii_lowercase().contains("<script"));
    assert!(!safe_svg.to_ascii_lowercase().contains("onload="));
    assert!(!safe_svg.to_ascii_lowercase().contains("https://"));
    assert!(!safe_svg.to_ascii_lowercase().contains("<!entity"));

    // 5. Synthetic ZIP decompression bomb (high ratio > 20x) -> blocked safely, original still verifiable
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("zeros.bin", opts).unwrap();
        zw.write_all(&vec![b'A'; 50_000]).unwrap();
        zw.finish().unwrap();
    }
    let bomb_bytes = zip_buf.into_inner();
    let rep5 = inspect_and_sanitize("bomb.zip", "application/zip", &bomb_bytes, &budget).unwrap();
    assert_eq!(rep5.storage_status, "stored");
    assert_eq!(rep5.parse_status, "failed");
    assert_eq!(rep5.parse_error_reason, "zip_bomb_ratio_exceeded");

    // 6. Oversized file exceeds max_file_bytes -> hard rejected
    let huge = vec![b'x'; 1024 * 1024 + 1];
    let rep6 = inspect_and_sanitize("huge.txt", "text/plain", &huge, &budget);
    assert!(matches!(
        rep6,
        Err(FileSecurityError::SizeLimitExceeded { .. })
    ));

    let _ = std::fs::remove_dir_all(&dir);
}
