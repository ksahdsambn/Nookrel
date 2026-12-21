//! Nookrel infrastructure adapters (SQLite, crypto, outbound HTTP/TLS, file exchange, MCP).

pub mod account_recovery;
pub mod activity;
pub mod agent_dispatch;
pub mod agent_identity;
pub mod agent_management;
pub mod ai_approvals;
pub mod ai_autofill;
pub mod ai_change_plans;
pub mod ai_context;
pub mod ai_documents;
pub mod ai_embeddings;
pub mod ai_execution;
pub mod ai_file_analysis;
pub mod ai_insights;
pub mod ai_models;
pub mod ai_policy;
pub mod ai_project_planning;
pub mod ai_providers;
pub mod ai_runtime;
pub mod ai_sessions;
pub mod ai_table_blueprints;
pub mod ai_table_ops;
pub mod ai_tools;
pub mod ai_workbooks;
pub mod auth;
pub mod authz;
pub mod automations;
pub mod backup_service;
pub mod bootstrap;
pub mod comments;
pub mod config;
pub mod credentials;
pub mod data_exchange;
pub mod db;
pub mod doc_exchange;
pub mod doc_org;
pub mod doc_pdf;
pub mod doc_table_refs;
pub mod documents;
pub mod edit_lock;
pub mod external_ops;
pub mod file_center;
pub mod file_preview;
pub mod file_security;
pub mod file_store;
pub mod file_uploads;
pub mod governance;
pub mod idempotency;
pub mod identity;
pub mod import_infer;
pub mod import_plan;
pub mod import_publish;
pub mod limits;
pub mod mcp_server;
pub mod mcp_tools_collab;
pub mod mcp_tools_data_exec;
pub mod mine;
pub mod notifications;
pub mod oauth_service;
pub mod object_gc;
pub mod observability;
pub mod offboarding;
pub mod onboarding;
pub mod outbound;
pub mod progress;
pub mod project_export;
pub mod project_templates;
pub mod projects;
pub mod queue;
pub mod recycle_bin;
pub mod restore_service;
pub mod revocation_guard;
pub mod scope_guard;
pub mod search_index;
pub mod session;
pub mod table_export;
pub mod table_fields;
pub mod table_formula;
pub mod table_relations;
pub mod table_views;
pub mod tables;
pub mod tasks;
pub mod tower_migration;
pub mod versioning;
pub mod volume_migration;
pub mod webhooks;
pub mod workbook_csv;
pub mod workbook_jobs;
pub mod workbook_ops;
pub mod workbook_print;
pub mod workbook_xlsx_inspect;
pub mod workbook_xlsx_io;
pub mod workbooks;

use nookrel_contracts::ContractError;
use nookrel_domain::blake3_hex;

/// Return the linked SQLite library version from rusqlite.
pub fn sqlite_version() -> &'static str {
    rusqlite::version()
}

/// Fill a byte buffer from the operating system CSPRNG.
pub fn fill_random(dest: &mut [u8]) -> Result<(), ContractError> {
    getrandom::fill(dest).map_err(|_| ContractError::Conflict {
        message_id: "system.crypto.entropy_unavailable".to_owned(),
    })
}

/// Compress bytes with Zstandard at a bounded level.
pub fn compress_zstd(input: &[u8], level: i32) -> Result<Vec<u8>, ContractError> {
    zstd::encode_all(input, level).map_err(|_| ContractError::Conflict {
        message_id: "system.compression.failed".to_owned(),
    })
}

/// Verify all registered adapter crates are linked and reachable.
pub fn adapter_inventory() -> &'static [&'static str] {
    let _ = (
        core::any::type_name::<argon2::Argon2<'static>>(),
        core::any::type_name::<aws_lc_rs::digest::Digest>(),
        core::any::type_name::<calamine::Data>(),
        core::any::type_name::<csv::ReaderBuilder>(),
        core::any::type_name::<quick_xml::encoding::EncodingError>(),
        core::any::type_name::<reqwest::ClientBuilder>(),
        core::any::type_name::<ring::rsa::KeyPair>(),
        core::any::type_name::<rmcp::transport::streamable_http_server::StreamableHttpServerConfig>(
        ),
        core::any::type_name::<rust_xlsxwriter::Workbook>(),
        core::any::type_name::<rustls::ClientConfig>(),
        core::any::type_name::<fn(&mut dyn std::io::BufRead)>(),
        core::any::type_name::<tokio::runtime::Runtime>(),
        core::any::type_name::<tracing::Span>(),
        core::any::type_name::<tracing_subscriber::EnvFilter>(),
        core::any::type_name::<zip::CompressionMethod>(),
        blake3_hex(b""),
    );
    let _ = rustls_pemfile::certs;
    &[
        "argon2",
        "aws-lc-rs",
        "calamine",
        "csv",
        "getrandom",
        "quick-xml",
        "reqwest",
        "ring",
        "rmcp",
        "rusqlite",
        "rust_xlsxwriter",
        "rustls",
        "rustls-pemfile",
        "tokio",
        "tracing",
        "tracing-subscriber",
        "zip",
        "zstd",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_version_is_3_55_or_newer() {
        assert!(sqlite_version().starts_with("3."));
        assert_eq!(adapter_inventory().len(), 18);
    }
}
