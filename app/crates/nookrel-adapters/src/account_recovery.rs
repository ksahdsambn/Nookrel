//! Temporary passwords, forced password change, one-time password reset,
//! identifier change with re-authentication, optional email verification,
//! and bilingual SMTP email invitation/recovery (T019).

use crate::auth::{AuthError, AuthService};
use crate::authz::is_active_human_root_admin_conn;
use crate::credentials::{CredentialError, CredentialService, MasterKeyRing};
use crate::db::{DbError, DbPool};
use crate::identity::{
    BoundedArgon2Hasher, IdentityError, normalize_email, normalize_username, validate_password,
};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::is_cloud_metadata_host;
use crate::session::{ActiveSession, SessionError, SessionService, require_recent_reauth};
use nookrel_domain::sha256_b64url;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::BufReader as StdBufReader;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;

const SYSTEM_SMTP_PROVIDER_NAME: &str = "system_smtp";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecoveryError {
    #[error("administrator privilege required")]
    Forbidden,
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("auth error: {0}")]
    Auth(#[from] AuthError),
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    #[error("invalid or expired action token")]
    InvalidOrExpiredToken,
    #[error("action token already used")]
    TokenAlreadyUsed,
    #[error("user not found")]
    UserNotFound,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("smtp delivery error: {0}")]
    Smtp(String),
    #[error("credential error: {0}")]
    Credential(#[from] CredentialError),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for RecoveryError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

fn default_smtp_tls_mode() -> String {
    "none".to_owned()
}

fn default_admin_smtp_tls_mode() -> String {
    "starttls".to_owned()
}

fn default_admin_smtp_port() -> u16 {
    587
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub from_addr: String,
    pub base_url: String,
    #[serde(default = "default_smtp_tls_mode")]
    pub tls_mode: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 1025,
            from_addr: "noreply@nookrel.local".to_owned(),
            base_url: "http://127.0.0.1:8080".to_owned(),
            tls_mode: default_smtp_tls_mode(),
            username: None,
            password: None,
        }
    }
}

impl std::fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("from_addr", &self.from_addr)
            .field("base_url", &self.base_url)
            .field("tls_mode", &self.tls_mode)
            .field("username", &self.username)
            .field("has_password", &self.password.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminSmtpSettingsView {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub username: String,
    pub has_password: bool,
    pub password_fingerprint: String,
    pub from_addr: String,
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AdminUpdateSmtpInput {
    pub enabled: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_admin_smtp_port")]
    pub port: u16,
    #[serde(default = "default_admin_smtp_tls_mode")]
    pub tls_mode: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub clear_password: bool,
    #[serde(default)]
    pub from_addr: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailTemplateKind {
    Invite,
    EmailVerify,
    PasswordReset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedMail {
    pub locale: String,
    pub subject: String,
    pub body: String,
}

fn normalize_mail_locale(raw: Option<&str>) -> &'static str {
    match raw.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref t) if t == "en" || t.starts_with("en-") => "en",
        _ => "zh-CN",
    }
}

/// Render bilingual (zh-CN / en) mail content preserving identical link path & expiry minutes.
pub fn render_bilingual_mail(
    kind: MailTemplateKind,
    locale_tag: Option<&str>,
    full_link: &str,
    expires_minutes: i64,
) -> RenderedMail {
    let locale = normalize_mail_locale(locale_tag);
    match (kind, locale) {
        (MailTemplateKind::Invite, "en") => RenderedMail {
            locale: "en".to_owned(),
            subject: "You are invited to join Nookrel".to_owned(),
            body: format!(
                "You have been invited to join the Nookrel team.\nLink: {full_link}\nValid for: {expires_minutes} minutes.\n"
            ),
        },
        (MailTemplateKind::Invite, _) => RenderedMail {
            locale: "zh-CN".to_owned(),
            subject: "邀请加入 Nookrel 团队".to_owned(),
            body: format!(
                "邀请加入 Nookrel 团队\n您受邀加入 Nookrel 团队。\n链接：{full_link}\n有效期：{expires_minutes} 分钟。\n"
            ),
        },
        (MailTemplateKind::EmailVerify, "en") => RenderedMail {
            locale: "en".to_owned(),
            subject: "Verify your Nookrel email".to_owned(),
            body: format!(
                "Please confirm your email address.\nLink: {full_link}\nValid for: {expires_minutes} minutes.\n"
            ),
        },
        (MailTemplateKind::EmailVerify, _) => RenderedMail {
            locale: "zh-CN".to_owned(),
            subject: "验证您的 Nookrel 邮箱".to_owned(),
            body: format!(
                "验证您的 Nookrel 邮箱\n请确认您的绑定邮箱。\n链接：{full_link}\n有效期：{expires_minutes} 分钟。\n"
            ),
        },
        (MailTemplateKind::PasswordReset, "en") => RenderedMail {
            locale: "en".to_owned(),
            subject: "Reset your Nookrel password".to_owned(),
            body: format!(
                "A one-time password reset was requested.\nLink: {full_link}\nValid for: {expires_minutes} minutes.\n"
            ),
        },
        (MailTemplateKind::PasswordReset, _) => RenderedMail {
            locale: "zh-CN".to_owned(),
            subject: "重置您的 Nookrel 登录密码".to_owned(),
            body: format!(
                "重置您的 Nookrel 登录密码\n您请求了一次性密码重置。\n链接：{full_link}\n有效期：{expires_minutes} 分钟。\n"
            ),
        },
    }
}

fn reject_crlf_or_nul(label: &str, value: &str) -> Result<(), RecoveryError> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(RecoveryError::Smtp(format!(
            "invalid control characters in SMTP {label}"
        )));
    }
    Ok(())
}

fn dot_stuff_smtp_body(body: &str) -> String {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 16);
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
    }
    out
}

/// Pure-Rust RFC 4648 standard Base64 encoder for SMTP `AUTH PLAIN` / `AUTH LOGIN`
/// and RFC 2047 `=?UTF-8?B?...?=` header encoding.
fn encode_base64_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Encode `Subject` per RFC 2047 (`=?UTF-8?B?...?=`) whenever non-ASCII characters appear,
/// splitting on UTF-8 character boundaries so every encoded-word is <= 75 characters.
pub fn encode_rfc2047_subject(subject: &str) -> String {
    if subject.is_ascii() && !subject.contains("=?") {
        return subject.to_owned();
    }
    const MAX_RAW_CHUNK_BYTES: usize = 45;
    let mut words = Vec::new();
    let mut cur = String::new();
    for ch in subject.chars() {
        if cur.len() + ch.len_utf8() > MAX_RAW_CHUNK_BYTES && !cur.is_empty() {
            words.push(format!("=?UTF-8?B?{}?=", encode_base64_std(cur.as_bytes())));
            cur.clear();
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        words.push(format!("=?UTF-8?B?{}?=", encode_base64_std(cur.as_bytes())));
    }
    words.join("\r\n ")
}

fn normalize_smtp_tls_mode(raw: &str) -> Result<&'static str, RecoveryError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "none" => Ok("none"),
        "starttls" => Ok("starttls"),
        "smtps" | "tls" | "ssl" => Ok("smtps"),
        other => Err(RecoveryError::InvalidInput(format!(
            "unsupported SMTP tls_mode '{other}' (expected 'none', 'starttls', or 'smtps')"
        ))),
    }
}

struct ClientPollReadAdapter<'a, 'b> {
    io: Pin<&'a mut TcpStream>,
    cx: &'a mut Context<'b>,
}

impl std::io::Read for ClientPollReadAdapter<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut read_buf = ReadBuf::new(buf);
        match AsyncRead::poll_read(self.io.as_mut(), self.cx, &mut read_buf) {
            Poll::Ready(Ok(())) => Ok(read_buf.filled().len()),
            Poll::Ready(Err(e)) => Err(e),
            Poll::Pending => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        }
    }
}

struct ClientPollWriteAdapter<'a, 'b> {
    io: Pin<&'a mut TcpStream>,
    cx: &'a mut Context<'b>,
}

impl std::io::Write for ClientPollWriteAdapter<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match AsyncWrite::poll_write(self.io.as_mut(), self.cx, buf) {
            Poll::Ready(r) => r,
            Poll::Pending => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match AsyncWrite::poll_flush(self.io.as_mut(), self.cx) {
            Poll::Ready(r) => r,
            Poll::Pending => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        }
    }
}

struct ClientTlsStream {
    io: TcpStream,
    conn: rustls::ClientConnection,
    eof: bool,
}

impl ClientTlsStream {
    fn new(
        io: TcpStream,
        config: Arc<rustls::ClientConfig>,
        server_name: rustls::pki_types::ServerName<'static>,
    ) -> Result<Self, RecoveryError> {
        let conn = rustls::ClientConnection::new(config, server_name)
            .map_err(|e| RecoveryError::Smtp(format!("TLS client init failed: {e}")))?;
        Ok(Self {
            io,
            conn,
            eof: false,
        })
    }

    fn drain_write(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        while self.conn.wants_write() {
            let mut writer = ClientPollWriteAdapter {
                io: Pin::new(&mut self.io),
                cx,
            };
            match self.conn.write_tls(&mut writer) {
                Ok(0) => {
                    return Poll::Ready(Err(std::io::Error::from(std::io::ErrorKind::WriteZero)));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Poll::Pending,
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for ClientTlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        use std::io::Read as _;
        let this = self.get_mut();
        loop {
            if this.conn.wants_write() {
                match this.drain_write(cx) {
                    Poll::Ready(Ok(())) => {}
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => return Poll::Pending,
                }
            }
            let mut tmp = [0u8; 4096];
            let max_len = buf.remaining().min(tmp.len());
            match this.conn.reader().read(&mut tmp[..max_len]) {
                Ok(0) => {
                    if this.eof {
                        return Poll::Ready(Ok(()));
                    }
                }
                Ok(n) => {
                    buf.put_slice(&tmp[..n]);
                    return Poll::Ready(Ok(()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Poll::Ready(Err(e)),
            }
            if !this.conn.wants_read() {
                return Poll::Ready(Ok(()));
            }
            let read_res = {
                let mut reader = ClientPollReadAdapter {
                    io: Pin::new(&mut this.io),
                    cx,
                };
                this.conn.read_tls(&mut reader)
            };
            match read_res {
                Ok(0) => {
                    this.eof = true;
                    return Poll::Ready(Ok(()));
                }
                Ok(_) => {
                    if let Err(e) = this.conn.process_new_packets() {
                        let _ = this.drain_write(cx);
                        return Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("SMTP TLS protocol error: {e}"),
                        )));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Poll::Pending,
                Err(e) => return Poll::Ready(Err(e)),
            }
        }
    }
}

impl AsyncWrite for ClientTlsStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        use std::io::Write as _;
        if self.conn.wants_write() {
            match self.drain_write(cx) {
                Poll::Ready(Ok(())) => {}
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }
        let n = self.conn.writer().write(buf)?;
        match self.drain_write(cx) {
            Poll::Ready(Ok(())) | Poll::Pending => Poll::Ready(Ok(n)),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.drain_write(cx) {
            Poll::Ready(Ok(())) => AsyncWrite::poll_flush(Pin::new(&mut self.io), cx),
            other => other,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.conn.send_close_notify();
        match self.drain_write(cx) {
            Poll::Ready(Ok(())) => AsyncWrite::poll_shutdown(Pin::new(&mut self.io), cx),
            other => other,
        }
    }
}

fn load_system_root_cert_store() -> Result<rustls::RootCertStore, RecoveryError> {
    let mut store = rustls::RootCertStore::empty();
    let mut candidate_files: Vec<std::path::PathBuf> = Vec::new();
    for env_key in ["NOOKREL_SMTP_CA_FILE", "SSL_CERT_FILE"] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                candidate_files.push(std::path::PathBuf::from(trimmed));
            }
        }
    }
    for sys_path in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem",
        "/etc/ssl/cert.pem",
        "/usr/local/share/certs/ca-root-nss.crt",
    ] {
        candidate_files.push(std::path::PathBuf::from(sys_path));
    }
    for path in candidate_files {
        if !path.is_file() {
            continue;
        }
        if let Ok(file) = File::open(&path) {
            let mut reader = StdBufReader::new(file);
            for cert in rustls_pemfile::certs(&mut reader).flatten() {
                let _ = store.add(cert);
            }
            if !store.is_empty() {
                break;
            }
        }
    }
    if store.is_empty()
        && let Ok(entries) = std::fs::read_dir(Path::new("/etc/ssl/certs"))
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| matches!(ext, "pem" | "crt"))
                && let Ok(file) = File::open(&p)
            {
                let mut reader = StdBufReader::new(file);
                for cert in rustls_pemfile::certs(&mut reader).flatten() {
                    let _ = store.add(cert);
                }
            }
        }
    }
    if store.is_empty() {
        return Err(RecoveryError::Smtp(
            "no system CA certificates found for SMTP TLS verification (set NOOKREL_SMTP_CA_FILE if using a custom root CA)".to_owned(),
        ));
    }
    Ok(store)
}

fn build_smtp_tls_client_config() -> Result<Arc<rustls::ClientConfig>, RecoveryError> {
    let root_store = load_system_root_cert_store()?;
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| RecoveryError::Smtp(format!("TLS protocol config error: {e}")))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

enum SmtpTransport {
    Plain(TcpStream),
    Tls(Box<ClientTlsStream>),
}

struct SmtpWireConn {
    transport: Option<SmtpTransport>,
    buf: Vec<u8>,
}

impl SmtpWireConn {
    fn new(transport: SmtpTransport) -> Self {
        Self {
            transport: Some(transport),
            buf: Vec::with_capacity(512),
        }
    }

    async fn upgrade_starttls(
        &mut self,
        tls_cfg: Arc<rustls::ClientConfig>,
        server_name: rustls::pki_types::ServerName<'static>,
    ) -> Result<(), RecoveryError> {
        if !self.buf.is_empty() {
            return Err(RecoveryError::Smtp(
                "unexpected pipelined bytes received prior to STARTTLS handshake".to_owned(),
            ));
        }
        let prev = self
            .transport
            .take()
            .ok_or_else(|| RecoveryError::Smtp("SMTP transport closed".to_owned()))?;
        match prev {
            SmtpTransport::Plain(tcp) => {
                let mut tls = ClientTlsStream::new(tcp, tls_cfg, server_name)?;
                tokio::time::timeout(std::time::Duration::from_secs(10), tls.flush())
                    .await
                    .map_err(|_| RecoveryError::Smtp("STARTTLS handshake timeout".to_owned()))?
                    .map_err(|e| RecoveryError::Smtp(format!("STARTTLS handshake failed: {e}")))?;
                self.transport = Some(SmtpTransport::Tls(Box::new(tls)));
                Ok(())
            }
            SmtpTransport::Tls(t) => {
                self.transport = Some(SmtpTransport::Tls(t));
                Err(RecoveryError::Smtp(
                    "SMTP connection is already TLS".to_owned(),
                ))
            }
        }
    }

    async fn write_cmd(&mut self, bytes: &[u8]) -> Result<(), RecoveryError> {
        let transport = self
            .transport
            .as_mut()
            .ok_or_else(|| RecoveryError::Smtp("SMTP transport closed".to_owned()))?;
        let fut = async {
            match transport {
                SmtpTransport::Plain(s) => {
                    s.write_all(bytes).await?;
                    s.flush().await
                }
                SmtpTransport::Tls(s) => {
                    s.write_all(bytes).await?;
                    s.flush().await
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), fut)
            .await
            .map_err(|_| RecoveryError::Smtp("SMTP write timeout".to_owned()))?
            .map_err(|e| RecoveryError::Smtp(redact_secrets(&e.to_string())))
    }

    async fn read_line(&mut self) -> Result<String, RecoveryError> {
        loop {
            if let Some(nl_pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = self.buf.drain(..=nl_pos).collect();
                return Ok(String::from_utf8_lossy(&line_bytes).into_owned());
            }
            if self.buf.len() > 16 * 1024 {
                return Err(RecoveryError::Smtp(
                    "SMTP reply line exceeded 16 KiB".to_owned(),
                ));
            }
            let transport = self
                .transport
                .as_mut()
                .ok_or_else(|| RecoveryError::Smtp("SMTP transport closed".to_owned()))?;
            let mut chunk = [0u8; 1024];
            let read_fut = async {
                match transport {
                    SmtpTransport::Plain(s) => s.read(&mut chunk).await,
                    SmtpTransport::Tls(s) => s.read(&mut chunk).await,
                }
            };
            let n = tokio::time::timeout(std::time::Duration::from_secs(10), read_fut)
                .await
                .map_err(|_| RecoveryError::Smtp("SMTP read timeout".to_owned()))?
                .map_err(|e| RecoveryError::Smtp(redact_secrets(&e.to_string())))?;
            if n == 0 {
                return Err(RecoveryError::Smtp(
                    "unexpected EOF from SMTP server".to_owned(),
                ));
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    async fn read_reply(&mut self) -> Result<(String, Vec<String>), RecoveryError> {
        let mut lines = Vec::new();
        loop {
            let line = self.read_line().await?;
            let is_final = line.len() < 4 || line.as_bytes()[3] == b' ';
            lines.push(line.clone());
            if is_final {
                return Ok((line, lines));
            }
        }
    }

    async fn expect_code(&mut self, prefix: &str) -> Result<Vec<String>, RecoveryError> {
        let (final_line, all_lines) = self.read_reply().await?;
        if !final_line.starts_with(prefix) {
            return Err(RecoveryError::Smtp(format!(
                "expected {prefix}xx, got: {}",
                redact_secrets(final_line.trim())
            )));
        }
        Ok(all_lines)
    }

    async fn auth_login(&mut self, user: &str, pass: &str) -> Result<(), RecoveryError> {
        self.write_cmd(b"AUTH LOGIN\r\n").await?;
        self.expect_code("334").await?;
        let u_b64 = format!("{}\r\n", encode_base64_std(user.as_bytes()));
        self.write_cmd(u_b64.as_bytes()).await?;
        self.expect_code("334").await?;
        let p_b64 = format!("{}\r\n", encode_base64_std(pass.as_bytes()));
        self.write_cmd(p_b64.as_bytes()).await?;
        self.expect_code("235").await?;
        Ok(())
    }
}

/// Production-ready RFC 5321/3207/4954/2047 SMTP sender supporting:
/// - `tls_mode`: `"none"` (loopback/Mailpit), `"starttls"` (port 587 explicit TLS), `"smtps"` (port 465 implicit TLS) via `rustls`
/// - `AUTH PLAIN` / `AUTH LOGIN` with optional `username` & `password`
/// - Pre-validated IP pinning (`TcpStream::connect(&socket_addrs[..])`) eliminating DNS-rebinding SSRF (`SEC-03`)
/// - RFC 2047 `=?UTF-8?B?...?=` Subject encoding + RFC 5322 `Date`, `Message-ID`, and `MIME-Version: 1.0` headers (`SEC-05`).
pub async fn send_smtp_mail(
    cfg: &SmtpConfig,
    to_addr: &str,
    mail: &RenderedMail,
) -> Result<(), RecoveryError> {
    reject_crlf_or_nul("host", &cfg.host)?;
    reject_crlf_or_nul("from_addr", &cfg.from_addr)?;
    reject_crlf_or_nul("to_addr", to_addr)?;
    reject_crlf_or_nul("subject", &mail.subject)?;
    reject_crlf_or_nul("locale", &mail.locale)?;
    let tls_mode = normalize_smtp_tls_mode(&cfg.tls_mode)?;
    if let Some(ref u) = cfg.username {
        reject_crlf_or_nul("username", u)?;
    }
    if let Some(ref p) = cfg.password {
        reject_crlf_or_nul("password", p)?;
    }
    if cfg.from_addr.contains('>')
        || cfg.from_addr.contains('<')
        || to_addr.contains('>')
        || to_addr.contains('<')
    {
        return Err(RecoveryError::Smtp(
            "angle brackets forbidden in SMTP envelope address".to_owned(),
        ));
    }

    let host_clean = cfg.host.trim();
    if host_clean.is_empty() || is_cloud_metadata_host(host_clean) {
        return Err(RecoveryError::Smtp(format!(
            "outbound policy rejected SMTP host '{host_clean}'"
        )));
    }

    // Validate SMTP destination through T010 outbound SSRF policy and connect directly to the
    // validated SocketAddrs (never re-resolving DNS on TcpStream::connect!).
    let addr = if host_clean.contains(':') && !host_clean.starts_with('[') {
        format!("[{host_clean}]:{}", cfg.port)
    } else {
        format!("{host_clean}:{}", cfg.port)
    };
    let socket_addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host(&addr)
        .await
        .map_err(|e| RecoveryError::Smtp(format!("resolve {addr}: {e}")))?
        .collect();
    let resolved: Vec<std::net::IpAddr> = socket_addrs.iter().map(|sa| sa.ip()).collect();
    let is_loopback_target = !resolved.is_empty() && resolved.iter().all(|ip| ip.is_loopback());
    let host_for_url = if host_clean.contains(':') && !host_clean.starts_with('[') {
        format!("[{host_clean}]")
    } else {
        host_clean.to_owned()
    };
    let policy_host = host_clean
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let policy = crate::outbound::OutboundPolicy {
        approved_targets: vec![crate::outbound::ApprovedTarget {
            host: policy_host.clone(),
            port: cfg.port,
            allow_http: true,
            allow_private_ip: is_loopback_target,
        }],
        max_redirects: 0,
    };
    let check_url = format!("http://{host_for_url}:{}", cfg.port);
    crate::outbound::validate_outbound_target(&check_url, &resolved, &policy)
        .map_err(|e| RecoveryError::Smtp(format!("outbound policy rejected {addr}: {e}")))?;

    let auth_user = cfg
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if auth_user.is_some() && tls_mode == "none" && !is_loopback_target {
        return Err(RecoveryError::Smtp(
            "SMTP authentication over unencrypted non-loopback connection is forbidden; use starttls or smtps"
                .to_owned(),
        ));
    }

    let io_timeout = std::time::Duration::from_secs(10);
    let tcp = tokio::time::timeout(io_timeout, TcpStream::connect(&socket_addrs[..]))
        .await
        .map_err(|_| RecoveryError::Smtp(format!("connect timeout to {addr}")))?
        .map_err(|e| RecoveryError::Smtp(format!("connect {addr}: {e}")))?;

    let mut conn = if tls_mode == "smtps" {
        let tls_cfg = build_smtp_tls_client_config()?;
        let server_name =
            rustls::pki_types::ServerName::try_from(policy_host.clone()).map_err(|e| {
                RecoveryError::Smtp(format!("invalid TLS server name '{policy_host}': {e}"))
            })?;
        let tls_stream = ClientTlsStream::new(tcp, tls_cfg, server_name)?;
        SmtpWireConn::new(SmtpTransport::Tls(Box::new(tls_stream)))
    } else {
        SmtpWireConn::new(SmtpTransport::Plain(tcp))
    };

    conn.expect_code("220").await?;
    conn.write_cmd(b"EHLO nookrel.local\r\n").await?;
    let mut ehlo_lines = conn.expect_code("250").await?;

    if tls_mode == "starttls" {
        let supports_starttls = ehlo_lines
            .iter()
            .any(|l| l.to_ascii_uppercase().contains("STARTTLS"));
        if !supports_starttls {
            return Err(RecoveryError::Smtp(
                "SMTP server did not advertise STARTTLS capability".to_owned(),
            ));
        }
        conn.write_cmd(b"STARTTLS\r\n").await?;
        conn.expect_code("220").await?;
        let tls_cfg = build_smtp_tls_client_config()?;
        let server_name =
            rustls::pki_types::ServerName::try_from(policy_host.clone()).map_err(|e| {
                RecoveryError::Smtp(format!("invalid TLS server name '{policy_host}': {e}"))
            })?;
        conn.upgrade_starttls(tls_cfg, server_name).await?;
        // RFC 3207 §4.2: client MUST issue a fresh EHLO after TLS handshake completes.
        conn.write_cmd(b"EHLO nookrel.local\r\n").await?;
        ehlo_lines = conn.expect_code("250").await?;
    }

    if let Some(user) = auth_user {
        let pass = cfg.password.as_deref().unwrap_or("");
        let ehlo_upper = ehlo_lines.join(" ").to_ascii_uppercase();
        let prefers_login_only = ehlo_upper.contains("AUTH")
            && ehlo_upper.contains("LOGIN")
            && !ehlo_upper.contains("PLAIN");
        if prefers_login_only {
            conn.auth_login(user, pass).await?;
        } else {
            let mut plain_buf = Vec::with_capacity(user.len() + pass.len() + 2);
            plain_buf.push(0);
            plain_buf.extend_from_slice(user.as_bytes());
            plain_buf.push(0);
            plain_buf.extend_from_slice(pass.as_bytes());
            let cmd = format!("AUTH PLAIN {}\r\n", encode_base64_std(&plain_buf));
            plain_buf.fill(0);
            conn.write_cmd(cmd.as_bytes()).await?;
            let (final_reply, _) = conn.read_reply().await?;
            if final_reply.starts_with("504") {
                conn.auth_login(user, pass).await?;
            } else if !final_reply.starts_with("235") {
                return Err(RecoveryError::Smtp(
                    "SMTP authentication failed (non-235 response)".to_owned(),
                ));
            }
        }
    }

    let mail_from = format!("MAIL FROM:<{}>\r\n", cfg.from_addr);
    conn.write_cmd(mail_from.as_bytes()).await?;
    conn.expect_code("250").await?;

    let rcpt_to = format!("RCPT TO:<{to_addr}>\r\n");
    conn.write_cmd(rcpt_to.as_bytes()).await?;
    conn.expect_code("250").await?;

    conn.write_cmd(b"DATA\r\n").await?;
    conn.expect_code("354").await?;

    let now_utc = OffsetDateTime::now_utc();
    let date_hdr = now_utc
        .format(&Rfc2822)
        .unwrap_or_else(|_| "Thu, 01 Jan 1970 00:00:00 +0000".to_owned());
    let msg_domain = cfg
        .from_addr
        .rsplit_once('@')
        .map(|(_, d)| d.trim())
        .filter(|d| !d.is_empty())
        .unwrap_or("nookrel.local");
    let msg_nonce = random_hex(12)?;
    let msg_id = format!(
        "<{}.{}@{}>",
        msg_nonce,
        now_utc.unix_timestamp(),
        msg_domain
    );
    let encoded_subject = encode_rfc2047_subject(&mail.subject);
    let safe_body = dot_stuff_smtp_body(&mail.body);
    let payload = format!(
        "From: <{}>\r\nTo: <{}>\r\nDate: {}\r\nMessage-ID: {}\r\nSubject: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\nX-Nookrel-Locale: {}\r\n\r\n{}\r\n.\r\n",
        cfg.from_addr, to_addr, date_hdr, msg_id, encoded_subject, mail.locale, safe_body
    );
    conn.write_cmd(payload.as_bytes()).await?;
    conn.expect_code("250").await?;

    let _ = conn.write_cmd(b"QUIT\r\n").await;
    Ok(())
}

fn random_hex(bytes_len: usize) -> Result<String, RecoveryError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| RecoveryError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetRequestOutcome {
    /// Email was verified and a one-time reset token was issued (and mailed if SMTP configured).
    Issued {
        raw_token: String,
        mailed: bool,
        locale: String,
    },
    /// Unknown or unverified email: suppressed without leaking account existence.
    Suppressed,
}

#[derive(Clone)]
struct EncryptedSmtpStore {
    credentials: CredentialService,
    keyring: Arc<MasterKeyRing>,
    default_base_url: String,
}

#[derive(Clone)]
pub struct AccountRecoveryService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    sessions: SessionService,
    smtp: Option<SmtpConfig>,
    encrypted_store: Option<EncryptedSmtpStore>,
}

impl AccountRecoveryService {
    pub fn new(
        pool: Arc<DbPool>,
        hasher: BoundedArgon2Hasher,
        sessions: SessionService,
        smtp: Option<SmtpConfig>,
    ) -> Self {
        Self {
            pool,
            hasher,
            sessions,
            smtp,
            encrypted_store: None,
        }
    }

    /// Enable SQLite-persisted runtime SMTP settings with password encrypted via `CredentialService`
    /// (`provider_name = "system_smtp"`), falling back to `self.smtp` (`NOOKREL_SMTP_*` env vars).
    pub fn with_encrypted_settings(
        mut self,
        credentials: CredentialService,
        keyring: Arc<MasterKeyRing>,
        default_base_url: String,
    ) -> Self {
        self.encrypted_store = Some(EncryptedSmtpStore {
            credentials,
            keyring,
            default_base_url,
        });
        self
    }

    pub async fn ensure_smtp_settings_table(&self) -> Result<(), RecoveryError> {
        self.pool
            .write(|conn| {
                conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS system_smtp_settings (
                        id INTEGER PRIMARY KEY CHECK (id = 1),
                        enabled INTEGER NOT NULL DEFAULT 0,
                        host TEXT NOT NULL DEFAULT '',
                        port INTEGER NOT NULL DEFAULT 587,
                        tls_mode TEXT NOT NULL DEFAULT 'starttls',
                        username TEXT NOT NULL DEFAULT '',
                        password_secret_uid TEXT,
                        password_fingerprint TEXT NOT NULL DEFAULT '',
                        from_addr TEXT NOT NULL DEFAULT '',
                        updated_by_uid TEXT NOT NULL DEFAULT '',
                        updated_at_ms INTEGER NOT NULL DEFAULT 0
                    );",
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    fn env_password_fingerprint(raw: &str) -> String {
        let digest = sha256_b64url(raw.as_bytes());
        format!("sha256:{}", &digest[..12])
    }

    fn default_base_url(&self, base_url_override: Option<&str>) -> String {
        if let Some(ov) = base_url_override.map(str::trim).filter(|s| !s.is_empty()) {
            return ov.trim_end_matches('/').to_owned();
        }
        if let Some(ref cfg) = self.smtp
            && !cfg.base_url.trim().is_empty()
        {
            return cfg.base_url.trim().trim_end_matches('/').to_owned();
        }
        if let Some(ref st) = self.encrypted_store
            && !st.default_base_url.trim().is_empty()
        {
            return st.default_base_url.trim().trim_end_matches('/').to_owned();
        }
        "http://127.0.0.1:8080".to_owned()
    }

    /// Resolve the active `SmtpConfig` (preferring SQLite `system_smtp_settings` over `NOOKREL_SMTP_*` env fallback).
    pub async fn resolve_active_smtp_config(
        &self,
        base_url_override: Option<&str>,
    ) -> Result<Option<SmtpConfig>, RecoveryError> {
        if let Some(ref store) = self.encrypted_store {
            struct DbSmtpRow {
                enabled: i64,
                host: String,
                port: i64,
                tls_mode: String,
                username: String,
                secret_uid: Option<String>,
                from_addr: String,
            }
            let db_row: Option<DbSmtpRow> = self
                .pool
                .read(|conn| {
                    let table_exists: Option<i64> = conn
                        .query_row(
                            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'system_smtp_settings' LIMIT 1",
                            [],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if table_exists.is_none() {
                        return Ok(None);
                    }
                    conn.query_row(
                        "SELECT enabled, host, port, tls_mode, username, password_secret_uid, from_addr
                         FROM system_smtp_settings WHERE id = 1",
                        [],
                        |r| {
                            Ok(DbSmtpRow {
                                enabled: r.get(0)?,
                                host: r.get(1)?,
                                port: r.get(2)?,
                                tls_mode: r.get(3)?,
                                username: r.get(4)?,
                                secret_uid: r.get(5)?,
                                from_addr: r.get(6)?,
                            })
                        },
                    )
                    .optional()
                    .map_err(DbError::from)
                })
                .await?;

            if let Some(row) = db_row {
                if row.enabled == 0 || row.host.trim().is_empty() {
                    return Ok(None);
                }
                let password = match row.secret_uid.as_deref().filter(|s| !s.is_empty()) {
                    Some(suid) => Some(
                        store
                            .credentials
                            .decrypt_provider_secret(&store.keyring, suid)
                            .await?,
                    ),
                    None => None,
                };
                let port = u16::try_from(row.port).unwrap_or(587);
                let username = if row.username.trim().is_empty() {
                    None
                } else {
                    Some(row.username)
                };
                return Ok(Some(SmtpConfig {
                    host: row.host,
                    port,
                    from_addr: row.from_addr,
                    base_url: self.default_base_url(base_url_override),
                    tls_mode: row.tls_mode,
                    username,
                    password,
                }));
            }
        }

        Ok(self.smtp.clone().map(|mut c| {
            if let Some(ov) = base_url_override.map(str::trim).filter(|s| !s.is_empty()) {
                c.base_url = ov.trim_end_matches('/').to_owned();
            }
            c
        }))
    }

    pub async fn is_mail_enabled(&self) -> bool {
        self.resolve_active_smtp_config(None)
            .await
            .ok()
            .flatten()
            .is_some()
    }

    async fn assert_active_human_root_admin_uid(
        &self,
        actor_uid: &str,
        request_id: &str,
        action: &str,
    ) -> Result<(), RecoveryError> {
        let actor = actor_uid.trim().to_owned();
        let ok = self
            .pool
            .read(move |conn| is_active_human_root_admin_conn(conn, &actor).map_err(DbError::from))
            .await?;
        if ok {
            return Ok(());
        }
        let rid = request_id.to_owned();
        let act_uid = actor_uid.trim().to_owned();
        let act_name = action.to_owned();
        let _ = self
            .pool
            .write(move |conn| {
                record_denied_audit(
                    conn,
                    &rid,
                    &act_uid,
                    &act_name,
                    "active human root_admin privilege required",
                )?;
                Ok(())
            })
            .await;
        Err(RecoveryError::Forbidden)
    }

    pub async fn get_admin_smtp_settings(
        &self,
        actor_uid: &str,
        request_id: &str,
    ) -> Result<AdminSmtpSettingsView, RecoveryError> {
        self.assert_active_human_root_admin_uid(actor_uid, request_id, "admin.smtp.get")
            .await?;
        self.ensure_smtp_settings_table().await?;
        let db_view: Option<AdminSmtpSettingsView> = self
            .pool
            .read(|conn| {
                conn.query_row(
                    "SELECT enabled, host, port, tls_mode, username,
                            password_secret_uid, password_fingerprint, from_addr
                     FROM system_smtp_settings WHERE id = 1",
                    [],
                    |r| {
                        let enabled = r.get::<_, i64>(0)? != 0;
                        let host: String = r.get(1)?;
                        let port = u16::try_from(r.get::<_, i64>(2)?).unwrap_or(587);
                        let tls_mode: String = r.get(3)?;
                        let username: String = r.get(4)?;
                        let secret_uid: Option<String> = r.get(5)?;
                        let fp: String = r.get(6)?;
                        let from_addr: String = r.get(7)?;
                        let has_password = secret_uid.as_deref().is_some_and(|s| !s.is_empty());
                        Ok(AdminSmtpSettingsView {
                            enabled,
                            host,
                            port,
                            tls_mode,
                            username,
                            has_password,
                            password_fingerprint: if has_password { fp } else { String::new() },
                            from_addr,
                            source: "database".to_owned(),
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        if let Some(v) = db_view {
            return Ok(v);
        }
        if let Some(ref env_cfg) = self.smtp {
            let (has_pw, fp) = match env_cfg.password.as_deref().filter(|s| !s.is_empty()) {
                Some(pw) => (true, Self::env_password_fingerprint(pw)),
                None => (false, String::new()),
            };
            return Ok(AdminSmtpSettingsView {
                enabled: !env_cfg.host.trim().is_empty(),
                host: env_cfg.host.clone(),
                port: env_cfg.port,
                tls_mode: env_cfg.tls_mode.clone(),
                username: env_cfg.username.clone().unwrap_or_default(),
                has_password: has_pw,
                password_fingerprint: fp,
                from_addr: env_cfg.from_addr.clone(),
                source: "env".to_owned(),
            });
        }
        Ok(AdminSmtpSettingsView {
            enabled: false,
            host: String::new(),
            port: 587,
            tls_mode: "starttls".to_owned(),
            username: String::new(),
            has_password: false,
            password_fingerprint: String::new(),
            from_addr: String::new(),
            source: "none".to_owned(),
        })
    }

    pub async fn update_admin_smtp_settings(
        &self,
        session: &ActiveSession,
        input: AdminUpdateSmtpInput,
        request_id: &str,
        now_ms: i64,
        max_reauth_age_ms: i64,
    ) -> Result<AdminSmtpSettingsView, RecoveryError> {
        self.assert_active_human_root_admin_uid(&session.user_uid, request_id, "admin.smtp.update")
            .await?;
        require_recent_reauth(session, now_ms, max_reauth_age_ms)?;
        let Some(ref store) = self.encrypted_store else {
            return Err(RecoveryError::Db(
                "encrypted SMTP settings store not initialized".to_owned(),
            ));
        };
        self.ensure_smtp_settings_table().await?;

        let tls_mode = normalize_smtp_tls_mode(&input.tls_mode)?.to_owned();
        let host = input.host.trim().to_owned();
        let username = input.username.trim().to_owned();
        let from_addr = input.from_addr.trim().to_owned();
        reject_crlf_or_nul("host", &host)
            .map_err(|e| RecoveryError::InvalidInput(e.to_string()))?;
        reject_crlf_or_nul("username", &username)
            .map_err(|e| RecoveryError::InvalidInput(e.to_string()))?;
        reject_crlf_or_nul("from_addr", &from_addr)
            .map_err(|e| RecoveryError::InvalidInput(e.to_string()))?;
        if let Some(ref pw) = input.password {
            reject_crlf_or_nul("password", pw)
                .map_err(|e| RecoveryError::InvalidInput(e.to_string()))?;
        }
        if !host.is_empty() && is_cloud_metadata_host(&host) {
            return Err(RecoveryError::InvalidInput(format!(
                "cloud metadata host is forbidden: {host}"
            )));
        }
        if from_addr.contains('<') || from_addr.contains('>') {
            return Err(RecoveryError::InvalidInput(
                "from_addr must be a plain email address without angle brackets".to_owned(),
            ));
        }
        if input.enabled {
            if host.is_empty() {
                return Err(RecoveryError::InvalidInput(
                    "SMTP host is required when enabled".to_owned(),
                ));
            }
            if input.port == 0 {
                return Err(RecoveryError::InvalidInput(
                    "SMTP port must be between 1 and 65535".to_owned(),
                ));
            }
            if normalize_email(Some(&from_addr))?.is_none() {
                return Err(RecoveryError::InvalidInput(
                    "valid SMTP from_addr email is required when enabled".to_owned(),
                ));
            }
        }
        let port = if input.port == 0 { 587 } else { input.port };

        let existing_secret: Option<(Option<String>, String)> = self
            .pool
            .read(|conn| {
                conn.query_row(
                    "SELECT password_secret_uid, password_fingerprint
                     FROM system_smtp_settings WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let prev_secret_uid = existing_secret
            .as_ref()
            .and_then(|(s, _)| s.clone())
            .filter(|s| !s.is_empty());
        let prev_fp = existing_secret
            .as_ref()
            .map(|(_, fp)| fp.clone())
            .unwrap_or_default();

        let new_pw_opt = input.password.as_deref().filter(|s| !s.is_empty());
        let (next_secret_uid, next_fp, secret_to_delete): (Option<String>, String, Option<String>) =
            if input.clear_password {
                (None, String::new(), prev_secret_uid)
            } else if let Some(new_pw) = new_pw_opt {
                let stored = store
                    .credentials
                    .store_provider_secret(
                        &store.keyring,
                        SYSTEM_SMTP_PROVIDER_NAME,
                        new_pw,
                        now_ms,
                    )
                    .await?;
                (Some(stored.secret_uid), stored.fingerprint, prev_secret_uid)
            } else if existing_secret.is_some() {
                (prev_secret_uid, prev_fp, None)
            } else if let Some(env_pw) = self
                .smtp
                .as_ref()
                .and_then(|c| c.password.as_deref())
                .filter(|s| !s.is_empty())
            {
                let stored = store
                    .credentials
                    .store_provider_secret(
                        &store.keyring,
                        SYSTEM_SMTP_PROVIDER_NAME,
                        env_pw,
                        now_ms,
                    )
                    .await?;
                (Some(stored.secret_uid), stored.fingerprint, None)
            } else {
                (None, String::new(), None)
            };

        let actor_uid = session.user_uid.clone();
        let rid = request_id.to_owned();
        let enabled_flag = input.enabled;
        let host_db = host.clone();
        let tls_db = tls_mode.clone();
        let user_db = username.clone();
        let suid_db = next_secret_uid.clone();
        let fp_db = next_fp.clone();
        let from_db = from_addr.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO system_smtp_settings (
                        id, enabled, host, port, tls_mode, username,
                        password_secret_uid, password_fingerprint, from_addr,
                        updated_by_uid, updated_at_ms
                     ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(id) DO UPDATE SET
                        enabled = excluded.enabled,
                        host = excluded.host,
                        port = excluded.port,
                        tls_mode = excluded.tls_mode,
                        username = excluded.username,
                        password_secret_uid = excluded.password_secret_uid,
                        password_fingerprint = excluded.password_fingerprint,
                        from_addr = excluded.from_addr,
                        updated_by_uid = excluded.updated_by_uid,
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        i64::from(enabled_flag),
                        host_db,
                        i64::from(port),
                        tls_db,
                        user_db,
                        suid_db,
                        fp_db,
                        from_db,
                        actor_uid,
                        now_ms,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'admin.smtp.updated', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor_uid,
                        format!(
                            "enabled={enabled_flag} host={host_db}:{port} tls_mode={tls_db} has_password={}",
                            suid_db.is_some()
                        ),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        if let Some(old_suid) = secret_to_delete {
            let _ = store.credentials.delete_provider_secret(&old_suid).await;
        }

        let has_password = next_secret_uid.is_some();
        Ok(AdminSmtpSettingsView {
            enabled: input.enabled,
            host,
            port,
            tls_mode,
            username,
            has_password,
            password_fingerprint: if has_password { next_fp } else { String::new() },
            from_addr,
            source: "database".to_owned(),
        })
    }

    pub async fn send_admin_test_smtp_mail(
        &self,
        actor_uid: &str,
        to_addr: &str,
        locale_tag: Option<&str>,
        base_url_override: Option<&str>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<String, RecoveryError> {
        self.assert_active_human_root_admin_uid(actor_uid, request_id, "admin.smtp.test")
            .await?;
        let recipient_norm = normalize_email(Some(to_addr))?.ok_or_else(|| {
            RecoveryError::InvalidInput("valid recipient to_addr is required".to_owned())
        })?;
        let cfg = self
            .resolve_active_smtp_config(base_url_override)
            .await?
            .ok_or_else(|| {
                RecoveryError::InvalidInput(
                    "SMTP mail delivery is not enabled or configured".to_owned(),
                )
            })?;

        let locale = normalize_mail_locale(locale_tag);
        let mail = if locale == "en" {
            RenderedMail {
                locale: "en".to_owned(),
                subject: "Nookrel SMTP Test Message".to_owned(),
                body: format!(
                    "This is a test message from your Nookrel instance ({}).\nSMTP configuration is working properly.\n",
                    cfg.base_url
                ),
            }
        } else {
            RenderedMail {
                locale: "zh-CN".to_owned(),
                subject: "Nookrel 邮件服务（SMTP）连通性测试".to_owned(),
                body: format!(
                    "Nookrel 邮件服务（SMTP）连通性测试\n这是一封来自 Nookrel 实例（{}）的测试邮件，当前 SMTP 配置工作正常。\n",
                    cfg.base_url
                ),
            }
        };

        send_smtp_mail(&cfg, &recipient_norm, &mail).await?;

        let rid = request_id.to_owned();
        let actor = actor_uid.trim().to_owned();
        let rcpt = recipient_norm.clone();
        let _ = self
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'admin.smtp.test_sent', 'allowed', ?3, ?4)",
                    params![rid, actor, format!("to={rcpt}"), now_ms.to_string()],
                )?;
                Ok(())
            })
            .await;

        Ok(if locale == "en" {
            format!("Test email delivered to {recipient_norm}")
        } else {
            format!("测试邮件已成功发送至 {recipient_norm}")
        })
    }

    async fn assert_root_admin(
        &self,
        admin_user_id: i64,
        request_id: &str,
        action: &str,
    ) -> Result<String, RecoveryError> {
        let role_row: Option<(String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT u.user_uid, tm.role
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.id = ?1 AND u.status = 'active' AND u.account_kind = 'human' AND tm.team_id = 1",
                    [admin_user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        match role_row {
            Some((uid, role)) if role == "root_admin" => Ok(uid),
            _ => {
                let rid = request_id.to_owned();
                let act = action.to_owned();
                let _ = self
                    .pool
                    .write(move |conn| {
                        record_denied_audit(
                            conn,
                            &rid,
                            &format!("user#{admin_user_id}"),
                            &act,
                            "root_admin privilege required",
                        )?;
                        Ok(())
                    })
                    .await;
                Err(RecoveryError::Forbidden)
            }
        }
    }

    /// Admin issues a temporary password (works even when mail is completely disabled!).
    /// Forces password change on next login and immediately revokes all existing sessions.
    pub async fn admin_issue_temp_password(
        &self,
        admin_user_id: i64,
        target_user_id: i64,
        request_id: &str,
        now_ms: i64,
    ) -> Result<String, RecoveryError> {
        let admin_uid = self
            .assert_root_admin(admin_user_id, request_id, "admin.reset_password")
            .await?;
        let temp_password = format!("Tmp#{}", random_hex(12)?);
        let new_hash = self.hasher.hash_password(&temp_password).await?;
        let rid = request_id.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE users
                     SET password_hash = ?1, must_change_password = 1, updated_at = ?2
                     WHERE id = ?3",
                    params![new_hash, now_ms.to_string(), target_user_id],
                )?;
                if n > 0 {
                    conn.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'admin.reset_password', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            admin_uid,
                            format!("issued temp password for user#{target_user_id}"),
                            now_ms.to_string()
                        ],
                    )?;
                }
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(RecoveryError::UserNotFound);
        }
        // Invalidate ALL old sessions immediately!
        let _ = self
            .sessions
            .logout_all_devices(target_user_id, now_ms)
            .await?;
        Ok(temp_password)
    }

    /// Complete forced password change (or voluntary password change): clears `must_change_password`
    /// and revokes all existing sessions.
    #[allow(clippy::too_many_arguments)]
    pub async fn change_password(
        &self,
        auth_svc: &AuthService,
        user_id: i64,
        username_norm: &str,
        request_id: &str,
        current_password: &str,
        new_password: &str,
        source_ip: &str,
        now_ms: i64,
    ) -> Result<(), RecoveryError> {
        let authenticated = auth_svc
            .authenticate(
                request_id,
                username_norm,
                current_password,
                source_ip,
                now_ms,
            )
            .await?;
        if authenticated.user_id != user_id {
            return Err(RecoveryError::Forbidden);
        }
        validate_password(new_password)?;
        let new_hash = self.hasher.hash_password(new_password).await?;
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users
                     SET password_hash = ?1, must_change_password = 0, updated_at = ?2
                     WHERE id = ?3",
                    params![new_hash, now_ms.to_string(), authenticated.user_id],
                )?;
                Ok(())
            })
            .await?;
        let _ = self
            .sessions
            .logout_all_devices(authenticated.user_id, now_ms)
            .await?;
        Ok(())
    }

    /// Change username or email (requires recent re-authentication on the active session).
    /// Changing email resets `email_verified = 0` until re-verified.
    #[allow(clippy::too_many_arguments)]
    pub async fn change_identifier_with_reauth(
        &self,
        session: &ActiveSession,
        request_id: &str,
        new_username: Option<&str>,
        new_email: Option<&str>,
        now_ms: i64,
        max_reauth_age_ms: i64,
    ) -> Result<(), RecoveryError> {
        require_recent_reauth(session, now_ms, max_reauth_age_ms)?;
        let norm_u = match new_username {
            Some(u) => Some((u.trim().to_owned(), normalize_username(u)?)),
            None => None,
        };
        let norm_e = match new_email {
            Some(e) => Some((e.trim().to_owned(), normalize_email(Some(e))?)),
            None => None,
        };
        let uid = session.user_id;
        let actor_uid = session.user_uid.clone();
        let rid = request_id.to_owned();
        let res: Result<(), RecoveryError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if let Some((raw_u, nu)) = norm_u {
                    let r = tx.execute(
                        "UPDATE users SET username_raw = ?1, username_norm = ?2, updated_at = ?3 WHERE id = ?4",
                        params![raw_u, nu, now_ms.to_string(), uid],
                    );
                    if let Err(rusqlite::Error::SqliteFailure(err, _)) = r
                        && err.extended_code.get() == 2067
                    {
                        return Ok(Err(RecoveryError::Identity(
                            IdentityError::DuplicateUsername,
                        )));
                    }
                    r?;
                }
                if let Some((raw_e, ne)) = norm_e {
                    let r = tx.execute(
                        "UPDATE users
                         SET email_raw = ?1, email_norm = ?2, email_verified = 0, updated_at = ?3
                         WHERE id = ?4",
                        params![
                            if raw_e.is_empty() { None } else { Some(raw_e) },
                            ne,
                            now_ms.to_string(),
                            uid
                        ],
                    );
                    if let Err(rusqlite::Error::SqliteFailure(err, _)) = r
                        && err.extended_code.get() == 2067
                    {
                        return Ok(Err(RecoveryError::Identity(IdentityError::DuplicateEmail)));
                    }
                    r?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'auth.identifier_changed', 'allowed', 'updated identifier after reauth', ?3)",
                    params![rid, actor_uid, now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Issue an optional email verification token and send bilingual mail if SMTP is configured.
    pub async fn request_email_verification(
        &self,
        user_id: i64,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<(String, bool), RecoveryError> {
        let user_row: Option<(Option<String>, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT email_norm, locale FROM users WHERE id = ?1",
                    [user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        let Some((Some(email), locale)) = user_row else {
            return Err(RecoveryError::UserNotFound);
        };

        let raw_token = format!("nkv_{}", random_hex(24)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let token_uid = format!("tok-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(60_000);
        let email_db = email.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO auth_action_tokens (
                        token_uid, purpose, user_id, target_email_norm, token_hash, expires_at_ms, created_at_ms
                     ) VALUES (?1, 'email_verify', ?2, ?3, ?4, ?5, ?6)",
                    params![token_uid, user_id, email_db, token_hash, expires_at_ms, now_ms],
                )?;
                Ok(())
            })
            .await?;

        let mailed = if let Some(ref cfg) = self.resolve_active_smtp_config(None).await? {
            let link = format!(
                "{}/verify-email/{raw_token}",
                cfg.base_url.trim_end_matches('/')
            );
            let msg = render_bilingual_mail(
                MailTemplateKind::EmailVerify,
                Some(&locale),
                &link,
                (ttl_ms / 60_000).max(1),
            );
            send_smtp_mail(cfg, &email, &msg).await?;
            true
        } else {
            false
        };
        Ok((raw_token, mailed))
    }

    /// Confirm an email verification token, marking `users.email_verified = 1`.
    pub async fn confirm_email_verification(
        &self,
        raw_token: &str,
        now_ms: i64,
    ) -> Result<(), RecoveryError> {
        let token_hash = sha256_b64url(raw_token.trim().as_bytes());
        let res: Result<(), RecoveryError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                struct VerifyRow {
                    tuid: String,
                    uid: i64,
                    target_email: Option<String>,
                    expires: i64,
                    used: Option<i64>,
                }
                let row: Option<VerifyRow> = tx
                    .query_row(
                        "SELECT token_uid, user_id, target_email_norm, expires_at_ms, used_at_ms
                         FROM auth_action_tokens
                         WHERE token_hash = ?1 AND purpose = 'email_verify'",
                        [token_hash],
                        |r| {
                            Ok(VerifyRow {
                                tuid: r.get(0)?,
                                uid: r.get(1)?,
                                target_email: r.get(2)?,
                                expires: r.get(3)?,
                                used: r.get(4)?,
                            })
                        },
                    )
                    .optional()?;
                let Some(VerifyRow {
                    tuid,
                    uid,
                    target_email,
                    expires,
                    used,
                }) = row
                else {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                };
                if used.is_some() {
                    return Ok(Err(RecoveryError::TokenAlreadyUsed));
                }
                if expires <= now_ms {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                }
                tx.execute(
                    "UPDATE auth_action_tokens SET used_at_ms = ?1 WHERE token_uid = ?2",
                    params![now_ms, tuid],
                )?;
                tx.execute(
                    "UPDATE users SET email_verified = 1, updated_at = ?1
                     WHERE id = ?2 AND email_norm = ?3",
                    params![now_ms.to_string(), uid, target_email],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Send a bilingual invitation email for an existing invite link (unknown/new recipient).
    pub async fn send_invite_email(
        &self,
        recipient_email: &str,
        invite_path: &str,
        locale_tag: Option<&str>,
        expires_minutes: i64,
    ) -> Result<RenderedMail, RecoveryError> {
        let Some(ref cfg) = self.resolve_active_smtp_config(None).await? else {
            return Err(RecoveryError::Smtp("smtp disabled".to_owned()));
        };
        let recipient_norm = normalize_email(Some(recipient_email))?
            .ok_or_else(|| RecoveryError::Smtp("invalid recipient email".to_owned()))?;
        let link = format!("{}{}", cfg.base_url.trim_end_matches('/'), invite_path);
        let mail =
            render_bilingual_mail(MailTemplateKind::Invite, locale_tag, &link, expires_minutes);
        send_smtp_mail(cfg, &recipient_norm, &mail).await?;
        Ok(mail)
    }

    /// Self-service password reset request by email.
    /// - Unverified email or unknown email -> `ResetRequestOutcome::Suppressed` (cannot recover!)
    /// - Verified email -> issues one-time token and sends mail in user's saved locale if SMTP configured.
    pub async fn request_password_reset_by_email(
        &self,
        raw_email: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<ResetRequestOutcome, RecoveryError> {
        let Some(email_norm) = normalize_email(Some(raw_email))? else {
            return Ok(ResetRequestOutcome::Suppressed);
        };
        let em = email_norm.clone();
        let row: Option<(i64, i64, String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT id, email_verified, locale, status FROM users WHERE email_norm = ?1",
                    [em],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some((user_id, email_verified, locale, status)) = row else {
            return Ok(ResetRequestOutcome::Suppressed);
        };
        if email_verified == 0 || status != "active" {
            return Ok(ResetRequestOutcome::Suppressed);
        }

        let raw_token = format!("nkrst_{}", random_hex(24)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let token_uid = format!("tok-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(60_000);
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO auth_action_tokens (
                        token_uid, purpose, user_id, target_email_norm, token_hash, expires_at_ms, created_at_ms
                     ) VALUES (?1, 'password_reset', ?2, NULL, ?3, ?4, ?5)",
                    params![token_uid, user_id, token_hash, expires_at_ms, now_ms],
                )?;
                Ok(())
            })
            .await?;

        let eff_locale = normalize_mail_locale(Some(&locale)).to_owned();
        let mailed = if let Some(ref cfg) = self.resolve_active_smtp_config(None).await? {
            let link = format!(
                "{}/reset-password/{raw_token}",
                cfg.base_url.trim_end_matches('/')
            );
            let msg = render_bilingual_mail(
                MailTemplateKind::PasswordReset,
                Some(&eff_locale),
                &link,
                (ttl_ms / 60_000).max(1),
            );
            send_smtp_mail(cfg, &email_norm, &msg).await?;
            true
        } else {
            false
        };

        Ok(ResetRequestOutcome::Issued {
            raw_token,
            mailed,
            locale: eff_locale,
        })
    }

    /// Consume a one-time password reset token, update password, and revoke all existing sessions.
    /// Security invariant (`SEC-06` / `SEC-4`): validates `token_hash` existence, user status,
    /// non-use, and expiry in SQLite BEFORE executing 19 MiB Argon2id `hash_password`.
    pub async fn consume_password_reset(
        &self,
        raw_token: &str,
        new_password: &str,
        now_ms: i64,
    ) -> Result<(), RecoveryError> {
        validate_password(new_password)?;
        let token_hash = sha256_b64url(raw_token.trim().as_bytes());
        let pre_hash = token_hash.clone();
        self.pool
            .read(move |conn| {
                let row: Option<(i64, Option<i64>, String)> = conn
                    .query_row(
                        "SELECT t.expires_at_ms, t.used_at_ms, u.status
                         FROM auth_action_tokens t
                         JOIN users u ON u.id = t.user_id
                         WHERE t.token_hash = ?1 AND t.purpose = 'password_reset'",
                        [pre_hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((expires, used, user_status)) = row else {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                };
                if user_status != "active" {
                    return Ok(Err(RecoveryError::Forbidden));
                }
                if used.is_some() {
                    return Ok(Err(RecoveryError::TokenAlreadyUsed));
                }
                if expires <= now_ms {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                }
                Ok(Ok(()))
            })
            .await??;

        let new_hash = self.hasher.hash_password(new_password).await?;

        let user_id_res: Result<i64, RecoveryError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(String, i64, i64, Option<i64>, String, String)> = tx
                    .query_row(
                        "SELECT t.token_uid, t.user_id, t.expires_at_ms, t.used_at_ms, u.status, u.user_uid
                         FROM auth_action_tokens t
                         JOIN users u ON u.id = t.user_id
                         WHERE t.token_hash = ?1 AND t.purpose = 'password_reset'",
                        [token_hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                    )
                    .optional()?;
                let Some((tuid, uid, expires, used, user_status, user_uid)) = row else {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                };
                if user_status != "active" {
                    return Ok(Err(RecoveryError::Forbidden));
                }
                if used.is_some() {
                    return Ok(Err(RecoveryError::TokenAlreadyUsed));
                }
                if expires <= now_ms {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                }
                let updated = tx.execute(
                    "UPDATE auth_action_tokens SET used_at_ms = ?1 WHERE token_uid = ?2 AND used_at_ms IS NULL",
                    params![now_ms, tuid],
                )?;
                if updated == 0 {
                    return Ok(Err(RecoveryError::TokenAlreadyUsed));
                }
                tx.execute(
                    "UPDATE users
                     SET password_hash = ?1, must_change_password = 0, updated_at = ?2
                     WHERE id = ?3",
                    params![new_hash, now_ms.to_string(), uid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'auth.password_reset.consume', 'allowed', 'password reset completed', ?3)",
                    params![tuid, user_uid, now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(uid))
            })
            .await?;

        let uid = user_id_res?;
        let _ = self.sessions.logout_all_devices(uid, now_ms).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bootstrap::{BootstrapService, InitRequest};
    use tokio::io::AsyncBufReadExt;
    use tokio::net::TcpListener;

    #[test]
    fn sec05_rfc2047_subject_encoding_is_ascii_clean_and_preserves_ascii() {
        assert_eq!(
            encode_rfc2047_subject("Reset your Nookrel password"),
            "Reset your Nookrel password"
        );
        let encoded_zh = encode_rfc2047_subject("邀请加入 Nookrel 团队");
        assert!(encoded_zh.is_ascii());
        assert!(encoded_zh.starts_with("=?UTF-8?B?"));
        assert!(encoded_zh.ends_with("?="));
        for line in encoded_zh.split("\r\n ") {
            assert!(line.len() <= 75, "encoded-word exceeded 75 chars: {line}");
        }
    }

    #[tokio::test]
    async fn sec05_encrypted_db_smtp_settings_and_auth_plain_headers() {
        let dir = std::env::temp_dir().join(format!(
            "nk-smtp-sec05-{}",
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("smtp.db");
        let pool = DbPool::open(&db_path, 1, 16).unwrap();
        let hasher = BoundedArgon2Hasher::single_core_default();
        let sessions = SessionService::new(pool.clone(), false);
        let boot = BootstrapService::new(pool.clone(), hasher.clone(), Some("init-smtp-sec05"));
        let init = boot
            .initialize(InitRequest {
                request_id: "r1".to_owned(),
                init_token: "init-smtp-sec05".to_owned(),
                team_name: "Nookrel".to_owned(),
                admin_username: "root_smtp".to_owned(),
                admin_email: Some("root@smtp.test".to_owned()),
                admin_password: "RootPassword#2026".to_owned(),
                visitor_locale: Some("zh-CN".to_owned()),
            })
            .await
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_auth = Arc::new(tokio::sync::Mutex::new(String::new()));
        let seen_data = Arc::new(tokio::sync::Mutex::new(String::new()));
        let auth_c = seen_auth.clone();
        let data_c = seen_data.clone();
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let (r, mut w) = stream.into_split();
                let mut reader = tokio::io::BufReader::new(r);
                let _ = w.write_all(b"220 mock.local ESMTP\r\n").await;
                let mut in_data = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    if in_data {
                        if line == ".\r\n" {
                            let _ = w.write_all(b"250 OK\r\n").await;
                            in_data = false;
                        } else {
                            data_c.lock().await.push_str(&line);
                        }
                    } else if line.starts_with("EHLO") {
                        let _ = w
                            .write_all(b"250-mock.local\r\n250 AUTH PLAIN LOGIN\r\n")
                            .await;
                    } else if line.starts_with("AUTH PLAIN ") {
                        *auth_c.lock().await = line.trim().to_owned();
                        let _ = w.write_all(b"235 Auth OK\r\n").await;
                    } else if line.starts_with("DATA") {
                        in_data = true;
                        let _ = w.write_all(b"354 Go ahead\r\n").await;
                    } else if line.starts_with("QUIT") {
                        let _ = w.write_all(b"221 Bye\r\n").await;
                        break;
                    } else {
                        let _ = w.write_all(b"250 OK\r\n").await;
                    }
                }
            }
        });

        let creds = CredentialService::new(pool.clone());
        let keyring = Arc::new(MasterKeyRing::new(1, [0x55u8; 32]));
        let rec = AccountRecoveryService::new(pool.clone(), hasher, sessions, None)
            .with_encrypted_settings(creds, keyring, "https://nookrel.example".to_owned());

        let admin_sess = ActiveSession {
            session_uid: "ses-1".to_owned(),
            user_id: init.admin_user.id,
            user_uid: init.admin_user.user_uid.clone(),
            username_norm: init.admin_user.username_norm.clone(),
            locale: "zh-CN".to_owned(),
            account_kind: "human".to_owned(),
            agent_uid: None,
            csrf_token: "csrf".to_owned(),
            device_label: "test".to_owned(),
            source_ip: "127.0.0.1".to_owned(),
            last_reauth_at_ms: 10_000,
            expires_at_ms: 99_999,
        };

        let secret_pw = "SuperSecretSmtpPass!9988";
        let view = rec
            .update_admin_smtp_settings(
                &admin_sess,
                AdminUpdateSmtpInput {
                    enabled: true,
                    host: "127.0.0.1".to_owned(),
                    port,
                    tls_mode: "none".to_owned(),
                    username: "mailer@nookrel.example".to_owned(),
                    password: Some(secret_pw.to_owned()),
                    clear_password: false,
                    from_addr: "noreply@nookrel.example".to_owned(),
                },
                "req-smtp-upd",
                10_500,
                600_000,
            )
            .await
            .unwrap();
        assert!(view.enabled);
        assert!(view.has_password);
        assert!(view.password_fingerprint.starts_with("sha256:"));
        assert_eq!(view.source, "database");

        // Test send uses encrypted DB credentials, AUTH PLAIN, RFC 2047 Subject, Date & Message-ID
        let msg = rec
            .send_admin_test_smtp_mail(
                &admin_sess.user_uid,
                "dest@nookrel.example",
                Some("zh-CN"),
                None,
                "req-smtp-test",
                11_000,
            )
            .await
            .unwrap();
        assert!(msg.contains("dest@nookrel.example"));
        assert!(seen_auth.lock().await.starts_with("AUTH PLAIN "));
        let captured = seen_data.lock().await.clone();
        assert!(captured.contains("Date: "));
        assert!(captured.contains("Message-ID: <"));
        assert!(captured.contains("MIME-Version: 1.0"));
        assert!(captured.contains("Subject: =?UTF-8?B?"));

        // Raw SQLite file MUST NOT contain plaintext SMTP password!
        drop(rec);
        drop(pool);
        let raw_db = std::fs::read(&db_path).unwrap();
        assert!(
            !raw_db
                .windows(secret_pw.len())
                .any(|w| w == secret_pw.as_bytes()),
            "plaintext SMTP password leaked in SQLite!"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
