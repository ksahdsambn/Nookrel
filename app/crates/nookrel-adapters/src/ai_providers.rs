//! Provider-Native AI Adapter Registry, Synthetic Connection Test & 5-Capability Probing (T111).
//!
//! Supported adapters:
//! - `openai_compatible`: `/chat/completions` + `/embeddings` (`Authorization: Bearer ...`)
//! - `anthropic_native`: `/v1/messages` (`x-api-key`, `anthropic-version: 2023-06-01`)
//! - `gemini_native`: `/v1beta/models/{model_id}:generateContent`, `:streamGenerateContent`, `:embedContent` (`x-goog-api-key`)
//!
//! Security invariants:
//! - Every outbound request and every redirect hop is validated against `OutboundPolicy`
//!   via `validate_redirect_chain` BEFORE sending, with `reqwest::redirect::Policy::none()`.
//! - ALL connection tests and capability probes use strictly synthetic payloads — NEVER any business data.
//! - Secrets are never logged or returned; error details are scrubbed via `redact_secrets`.

use crate::observability::redact_secrets;
use crate::outbound::{OutboundError, OutboundPolicy, validate_redirect_chain};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const SYNTHETIC_CONNECTION_PROMPT: &str = "Nookrel synthetic connection check";
pub const SYNTHETIC_STREAM_PROMPT: &str = "Nookrel synthetic streaming probe";
pub const SYNTHETIC_STRUCTURED_PROMPT: &str = "Nookrel synthetic structured output probe";
pub const SYNTHETIC_TOOLS_PROMPT: &str = "Nookrel synthetic tool call probe";
pub const SYNTHETIC_VISION_PROMPT: &str = "Nookrel synthetic vision probe";
pub const SYNTHETIC_EMBEDDING_INPUT: &str = "Nookrel synthetic embedding check";

/// 1x1 transparent PNG encoded as base64 for synthetic-only vision capability probing.
pub const SYNTHETIC_TINY_PNG_BASE64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("unsupported adapter_kind: {0}")]
    UnsupportedAdapter(String),
    #[error("outbound denied: {0}")]
    OutboundDenied(String),
    #[error("invalid url: {0}")]
    InvalidUrl(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterKind {
    OpenAiCompatible,
    AnthropicNative,
    GeminiNative,
}

impl AdapterKind {
    pub fn parse(raw: &str) -> Result<Self, ProviderError> {
        match raw.trim() {
            "openai_compatible" => Ok(Self::OpenAiCompatible),
            "anthropic_native" => Ok(Self::AnthropicNative),
            "gemini_native" => Ok(Self::GeminiNative),
            other => Err(ProviderError::UnsupportedAdapter(other.to_owned())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "openai_compatible",
            Self::AnthropicNative => "anthropic_native",
            Self::GeminiNative => "gemini_native",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    Connection,
    Streaming,
    StructuredOutput,
    Tools,
    Vision,
    Embedding,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelCapabilities {
    pub streaming: bool,
    pub structured_output: bool,
    pub tools: bool,
    pub vision: bool,
    pub embedding: bool,
    pub text_assist_only: bool,
    pub in_app_weights: bool,
    pub probed_at_ms: i64,
    pub diagnostics: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub adapter_kind: String,
    pub target_host: String,
    pub latency_ms: u64,
    pub synthetic_only: bool,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ProviderRequestConfig<'a> {
    pub base_url: &'a str,
    pub model_id: &'a str,
    pub api_key: &'a str,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub struct PreparedProbeRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

pub trait ModelProviderAdapter: Send + Sync {
    fn kind(&self) -> AdapterKind;

    /// Build a strictly synthetic probe request for the given capability.
    /// Returns `None` if this adapter does not natively support the capability (e.g. Anthropic embeddings).
    fn build_probe_request(
        &self,
        cfg: &ProviderRequestConfig<'_>,
        probe: ProbeKind,
    ) -> Option<PreparedProbeRequest>;

    /// Evaluate the provider HTTP response for a synthetic probe.
    fn evaluate_probe_response(
        &self,
        probe: ProbeKind,
        status: u16,
        content_type: &str,
        body: &[u8],
    ) -> Result<(), String>;
}

pub struct OpenAiCompatibleAdapter;
pub struct AnthropicNativeAdapter;
pub struct GeminiNativeAdapter;

pub fn resolve_adapter(adapter_kind: &str) -> Result<Box<dyn ModelProviderAdapter>, ProviderError> {
    match AdapterKind::parse(adapter_kind)? {
        AdapterKind::OpenAiCompatible => Ok(Box::new(OpenAiCompatibleAdapter)),
        AdapterKind::AnthropicNative => Ok(Box::new(AnthropicNativeAdapter)),
        AdapterKind::GeminiNative => Ok(Box::new(GeminiNativeAdapter)),
    }
}

fn trim_base_url(base_url: &str) -> &str {
    base_url.trim().trim_end_matches('/')
}

fn scrub_message(raw: &str, api_key: &str) -> String {
    let mut cleaned = redact_secrets(raw);
    if !api_key.is_empty() && cleaned.contains(api_key) {
        cleaned = cleaned.replace(api_key, "[REDACTED]");
    }
    cleaned
}

fn is_json_object_str(raw: &str) -> bool {
    let trimmed = raw.trim();
    if let Ok(Value::Object(_)) = serde_json::from_str::<Value>(trimmed) {
        return true;
    }
    // Also accept fenced ```json ... ``` payloads
    if let Some(rest) = trimmed.strip_prefix("```json")
        && let Some(inner) = rest.strip_suffix("```")
        && let Ok(Value::Object(_)) = serde_json::from_str::<Value>(inner.trim())
    {
        return true;
    }
    false
}

impl ModelProviderAdapter for OpenAiCompatibleAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::OpenAiCompatible
    }

    fn build_probe_request(
        &self,
        cfg: &ProviderRequestConfig<'_>,
        probe: ProbeKind,
    ) -> Option<PreparedProbeRequest> {
        let base = trim_base_url(cfg.base_url);
        let headers = vec![(
            "Authorization".to_owned(),
            format!("Bearer {}", cfg.api_key),
        )];
        let chat_url = format!("{base}/chat/completions");

        match probe {
            ProbeKind::Connection => Some(PreparedProbeRequest {
                url: chat_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "messages": [{ "role": "user", "content": SYNTHETIC_CONNECTION_PROMPT }],
                    "max_tokens": 8,
                    "temperature": 0
                }),
            }),
            ProbeKind::Streaming => Some(PreparedProbeRequest {
                url: chat_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "messages": [{ "role": "user", "content": SYNTHETIC_STREAM_PROMPT }],
                    "max_tokens": 8,
                    "stream": true
                }),
            }),
            ProbeKind::StructuredOutput => Some(PreparedProbeRequest {
                url: chat_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "messages": [{ "role": "user", "content": SYNTHETIC_STRUCTURED_PROMPT }],
                    "max_tokens": 32,
                    "response_format": {
                        "type": "json_schema",
                        "json_schema": {
                            "name": "nookrel_synthetic_probe",
                            "strict": true,
                            "schema": {
                                "type": "object",
                                "properties": {
                                    "ok": { "type": "boolean" }
                                },
                                "required": ["ok"],
                                "additionalProperties": false
                            }
                        }
                    }
                }),
            }),
            ProbeKind::Tools => Some(PreparedProbeRequest {
                url: chat_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "messages": [{ "role": "user", "content": SYNTHETIC_TOOLS_PROMPT }],
                    "max_tokens": 32,
                    "tools": [{
                        "type": "function",
                        "function": {
                            "name": "nookrel_synthetic_ping",
                            "description": "Synthetic capability probe tool",
                            "parameters": {
                                "type": "object",
                                "properties": {
                                    "ping": { "type": "string" }
                                },
                                "required": ["ping"]
                            }
                        }
                    }],
                    "tool_choice": "auto"
                }),
            }),
            ProbeKind::Vision => Some(PreparedProbeRequest {
                url: chat_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "messages": [{
                        "role": "user",
                        "content": [
                            { "type": "text", "text": SYNTHETIC_VISION_PROMPT },
                            {
                                "type": "image_url",
                                "image_url": {
                                    "url": format!("data:image/png;base64,{SYNTHETIC_TINY_PNG_BASE64}")
                                }
                            }
                        ]
                    }],
                    "max_tokens": 16
                }),
            }),
            ProbeKind::Embedding => Some(PreparedProbeRequest {
                url: format!("{base}/embeddings"),
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "input": SYNTHETIC_EMBEDDING_INPUT
                }),
            }),
        }
    }

    fn evaluate_probe_response(
        &self,
        probe: ProbeKind,
        status: u16,
        content_type: &str,
        body: &[u8],
    ) -> Result<(), String> {
        if !(200..=299).contains(&status) {
            return Err(format!("http_{status}"));
        }
        match probe {
            ProbeKind::Streaming => {
                let text = String::from_utf8_lossy(body);
                if content_type
                    .to_ascii_lowercase()
                    .contains("text/event-stream")
                    || text.contains("data:")
                    || text.contains("[DONE]")
                {
                    Ok(())
                } else {
                    Err("response is not an SSE stream".to_owned())
                }
            }
            ProbeKind::Connection | ProbeKind::Vision => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                if parsed.get("choices").and_then(Value::as_array).is_some() {
                    Ok(())
                } else {
                    Err("missing choices array".to_owned())
                }
            }
            ProbeKind::StructuredOutput => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let content = parsed
                    .pointer("/choices/0/message/content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if is_json_object_str(content) {
                    Ok(())
                } else {
                    Err("message content is not a valid JSON object".to_owned())
                }
            }
            ProbeKind::Tools => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let has_tool_calls = parsed
                    .pointer("/choices/0/message/tool_calls")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| !arr.is_empty());
                let finish_reason_tools = parsed
                    .pointer("/choices/0/finish_reason")
                    .and_then(Value::as_str)
                    == Some("tool_calls");
                if has_tool_calls || finish_reason_tools {
                    Ok(())
                } else {
                    Err("model did not return tool_calls".to_owned())
                }
            }
            ProbeKind::Embedding => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let has_vec = parsed
                    .pointer("/data/0/embedding")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| !arr.is_empty() && arr.iter().all(Value::is_number));
                if has_vec {
                    Ok(())
                } else {
                    Err("missing numeric embedding vector".to_owned())
                }
            }
        }
    }
}

impl ModelProviderAdapter for AnthropicNativeAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::AnthropicNative
    }

    fn build_probe_request(
        &self,
        cfg: &ProviderRequestConfig<'_>,
        probe: ProbeKind,
    ) -> Option<PreparedProbeRequest> {
        let base = trim_base_url(cfg.base_url);
        let messages_url = if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        };
        let headers = vec![
            ("x-api-key".to_owned(), cfg.api_key.to_owned()),
            ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
        ];

        match probe {
            ProbeKind::Connection => Some(PreparedProbeRequest {
                url: messages_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "max_tokens": 16,
                    "messages": [{ "role": "user", "content": SYNTHETIC_CONNECTION_PROMPT }]
                }),
            }),
            ProbeKind::Streaming => Some(PreparedProbeRequest {
                url: messages_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "max_tokens": 16,
                    "stream": true,
                    "messages": [{ "role": "user", "content": SYNTHETIC_STREAM_PROMPT }]
                }),
            }),
            ProbeKind::StructuredOutput => Some(PreparedProbeRequest {
                url: messages_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "max_tokens": 64,
                    "system": "Return ONLY a valid JSON object matching {\"ok\": true}.",
                    "messages": [{ "role": "user", "content": SYNTHETIC_STRUCTURED_PROMPT }]
                }),
            }),
            ProbeKind::Tools => Some(PreparedProbeRequest {
                url: messages_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "max_tokens": 64,
                    "tools": [{
                        "name": "nookrel_synthetic_ping",
                        "description": "Synthetic capability probe tool",
                        "input_schema": {
                            "type": "object",
                            "properties": {
                                "ping": { "type": "string" }
                            },
                            "required": ["ping"]
                        }
                    }],
                    "tool_choice": { "type": "auto" },
                    "messages": [{ "role": "user", "content": SYNTHETIC_TOOLS_PROMPT }]
                }),
            }),
            ProbeKind::Vision => Some(PreparedProbeRequest {
                url: messages_url,
                headers,
                body: json!({
                    "model": cfg.model_id,
                    "max_tokens": 32,
                    "messages": [{
                        "role": "user",
                        "content": [
                            { "type": "text", "text": SYNTHETIC_VISION_PROMPT },
                            {
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": "image/png",
                                    "data": SYNTHETIC_TINY_PNG_BASE64
                                }
                            }
                        ]
                    }]
                }),
            }),
            ProbeKind::Embedding => None,
        }
    }

    fn evaluate_probe_response(
        &self,
        probe: ProbeKind,
        status: u16,
        content_type: &str,
        body: &[u8],
    ) -> Result<(), String> {
        if !(200..=299).contains(&status) {
            return Err(format!("http_{status}"));
        }
        match probe {
            ProbeKind::Streaming => {
                let text = String::from_utf8_lossy(body);
                if content_type
                    .to_ascii_lowercase()
                    .contains("text/event-stream")
                    || text.contains("event:")
                    || text.contains("data:")
                {
                    Ok(())
                } else {
                    Err("response is not an SSE stream".to_owned())
                }
            }
            ProbeKind::Connection | ProbeKind::Vision => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                if parsed.get("content").and_then(Value::as_array).is_some() {
                    Ok(())
                } else {
                    Err("missing content array".to_owned())
                }
            }
            ProbeKind::StructuredOutput => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let has_json =
                    parsed
                        .get("content")
                        .and_then(Value::as_array)
                        .is_some_and(|blocks| {
                            blocks.iter().any(|b| {
                                b.get("text")
                                    .and_then(Value::as_str)
                                    .is_some_and(is_json_object_str)
                            })
                        });
                if has_json {
                    Ok(())
                } else {
                    Err("anthropic content block is not a valid JSON object".to_owned())
                }
            }
            ProbeKind::Tools => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let has_tool_use =
                    parsed
                        .get("content")
                        .and_then(Value::as_array)
                        .is_some_and(|blocks| {
                            blocks
                                .iter()
                                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
                        });
                let stop_tool =
                    parsed.get("stop_reason").and_then(Value::as_str) == Some("tool_use");
                if has_tool_use || stop_tool {
                    Ok(())
                } else {
                    Err("anthropic response missing tool_use block".to_owned())
                }
            }
            ProbeKind::Embedding => Err("anthropic_native does not support embeddings".to_owned()),
        }
    }
}

impl ModelProviderAdapter for GeminiNativeAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::GeminiNative
    }

    fn build_probe_request(
        &self,
        cfg: &ProviderRequestConfig<'_>,
        probe: ProbeKind,
    ) -> Option<PreparedProbeRequest> {
        let base = trim_base_url(cfg.base_url);
        let model_prefix = if base.ends_with("/v1beta") {
            format!("{base}/models/{}", cfg.model_id)
        } else {
            format!("{base}/v1beta/models/{}", cfg.model_id)
        };
        let headers = vec![("x-goog-api-key".to_owned(), cfg.api_key.to_owned())];

        match probe {
            ProbeKind::Connection => Some(PreparedProbeRequest {
                url: format!("{model_prefix}:generateContent"),
                headers,
                body: json!({
                    "contents": [{
                        "role": "user",
                        "parts": [{ "text": SYNTHETIC_CONNECTION_PROMPT }]
                    }]
                }),
            }),
            ProbeKind::Streaming => Some(PreparedProbeRequest {
                url: format!("{model_prefix}:streamGenerateContent"),
                headers,
                body: json!({
                    "contents": [{
                        "role": "user",
                        "parts": [{ "text": SYNTHETIC_STREAM_PROMPT }]
                    }]
                }),
            }),
            ProbeKind::StructuredOutput => Some(PreparedProbeRequest {
                url: format!("{model_prefix}:generateContent"),
                headers,
                body: json!({
                    "contents": [{
                        "role": "user",
                        "parts": [{ "text": SYNTHETIC_STRUCTURED_PROMPT }]
                    }],
                    "generationConfig": {
                        "responseMimeType": "application/json",
                        "responseSchema": {
                            "type": "OBJECT",
                            "properties": {
                                "ok": { "type": "BOOLEAN" }
                            },
                            "required": ["ok"]
                        }
                    }
                }),
            }),
            ProbeKind::Tools => Some(PreparedProbeRequest {
                url: format!("{model_prefix}:generateContent"),
                headers,
                body: json!({
                    "contents": [{
                        "role": "user",
                        "parts": [{ "text": SYNTHETIC_TOOLS_PROMPT }]
                    }],
                    "tools": [{
                        "functionDeclarations": [{
                            "name": "nookrel_synthetic_ping",
                            "description": "Synthetic capability probe tool",
                            "parameters": {
                                "type": "OBJECT",
                                "properties": {
                                    "ping": { "type": "STRING" }
                                },
                                "required": ["ping"]
                            }
                        }]
                    }]
                }),
            }),
            ProbeKind::Vision => Some(PreparedProbeRequest {
                url: format!("{model_prefix}:generateContent"),
                headers,
                body: json!({
                    "contents": [{
                        "role": "user",
                        "parts": [
                            { "text": SYNTHETIC_VISION_PROMPT },
                            {
                                "inlineData": {
                                    "mimeType": "image/png",
                                    "data": SYNTHETIC_TINY_PNG_BASE64
                                }
                            }
                        ]
                    }]
                }),
            }),
            ProbeKind::Embedding => Some(PreparedProbeRequest {
                url: format!("{model_prefix}:embedContent"),
                headers,
                body: json!({
                    "model": format!("models/{}", cfg.model_id),
                    "content": {
                        "parts": [{ "text": SYNTHETIC_EMBEDDING_INPUT }]
                    }
                }),
            }),
        }
    }

    fn evaluate_probe_response(
        &self,
        probe: ProbeKind,
        status: u16,
        content_type: &str,
        body: &[u8],
    ) -> Result<(), String> {
        if !(200..=299).contains(&status) {
            return Err(format!("http_{status}"));
        }
        match probe {
            ProbeKind::Streaming => {
                let text = String::from_utf8_lossy(body);
                if content_type
                    .to_ascii_lowercase()
                    .contains("text/event-stream")
                    || text.contains("data:")
                {
                    return Ok(());
                }
                if let Ok(parsed) = serde_json::from_slice::<Value>(body) {
                    let has_candidates = parsed.get("candidates").is_some()
                        || parsed
                            .as_array()
                            .is_some_and(|arr| arr.iter().any(|v| v.get("candidates").is_some()));
                    if has_candidates {
                        return Ok(());
                    }
                }
                Err("response is not a Gemini stream".to_owned())
            }
            ProbeKind::Connection | ProbeKind::Vision => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                if parsed.get("candidates").and_then(Value::as_array).is_some() {
                    Ok(())
                } else {
                    Err("missing candidates array".to_owned())
                }
            }
            ProbeKind::StructuredOutput => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let text = parsed
                    .pointer("/candidates/0/content/parts/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if is_json_object_str(text) {
                    Ok(())
                } else {
                    Err("gemini candidate text is not a valid JSON object".to_owned())
                }
            }
            ProbeKind::Tools => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let has_fn_call = parsed
                    .pointer("/candidates/0/content/parts")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| parts.iter().any(|p| p.get("functionCall").is_some()));
                if has_fn_call {
                    Ok(())
                } else {
                    Err("gemini response missing functionCall part".to_owned())
                }
            }
            ProbeKind::Embedding => {
                let parsed: Value =
                    serde_json::from_slice(body).map_err(|_| "invalid json response".to_owned())?;
                let has_vec = parsed
                    .pointer("/embedding/values")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| !arr.is_empty() && arr.iter().all(Value::is_number));
                if has_vec {
                    Ok(())
                } else {
                    Err("missing gemini embedding.values vector".to_owned())
                }
            }
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn parse_url_host_port(url: &str) -> Result<(String, String, u16), ProviderError> {
    if url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err(ProviderError::InvalidUrl(
            "invalid characters in URL".to_owned(),
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| ProviderError::InvalidUrl("URL missing scheme".to_owned()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(ProviderError::OutboundDenied(format!(
            "disallowed scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(ProviderError::InvalidUrl(
            "empty authority or userinfo forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| ProviderError::InvalidUrl("unclosed ipv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| ProviderError::InvalidUrl("invalid port".to_owned()))?
        } else {
            return Err(ProviderError::InvalidUrl(
                "unexpected trailing characters after ipv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| ProviderError::InvalidUrl("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err(ProviderError::InvalidUrl(
            "empty host or zero port".to_owned(),
        ));
    }
    Ok((scheme, host, port))
}

fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, ProviderError> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err(ProviderError::OutboundDenied(
            "empty redirect Location header".to_owned(),
        ));
    }
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return Ok(loc.to_owned());
    }
    if loc.contains("://") {
        return Err(ProviderError::OutboundDenied(
            "disallowed redirect scheme".to_owned(),
        ));
    }
    let (scheme, host, port) = parse_url_host_port(current_url)?;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else if (scheme == "https" && port == 443) || (scheme == "http" && port == 80) {
        host
    } else {
        format!("{host}:{port}")
    };
    if loc.starts_with('/') {
        Ok(format!("{scheme}://{authority}{loc}"))
    } else {
        Ok(format!("{scheme}://{authority}/{loc}"))
    }
}

async fn resolve_ips_strict(host: &str, port: u16) -> Result<Vec<IpAddr>, ProviderError> {
    if crate::ai_models::is_cloud_metadata_host(host) {
        return Err(ProviderError::OutboundDenied(format!(
            "cloud metadata host is unconditionally forbidden: {host}"
        )));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Ok(vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]);
    }
    let lookup = tokio::time::timeout(
        Duration::from_millis(1_500),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    if let Ok(Ok(addrs)) = lookup {
        let mut ips: Vec<IpAddr> = Vec::new();
        for addr in addrs {
            let ip = addr.ip();
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        if !ips.is_empty() {
            return Ok(ips);
        }
    }
    Err(ProviderError::OutboundDenied(format!(
        "failed to resolve host: {host}"
    )))
}

fn map_outbound_err(err: OutboundError) -> ProviderError {
    ProviderError::OutboundDenied(err.to_string())
}

enum SendOutcome {
    Response {
        status: u16,
        content_type: String,
        body: Vec<u8>,
        target_host: String,
    },
    TransportError {
        target_host: String,
        message: String,
    },
}

/// Send a POST request with per-hop SSRF & redirect policy enforcement.
/// Policy violations return `Err(ProviderError::OutboundDenied)`.
/// Transport / network errors return `Ok(SendOutcome::TransportError)` with redacted messages.
async fn send_validated_post(
    policy: &OutboundPolicy,
    prepared: &PreparedProbeRequest,
    api_key: &str,
    timeout_ms: u64,
) -> Result<SendOutcome, ProviderError> {
    let timeout = Duration::from_millis(timeout_ms.clamp(1_000, 30_000));
    let (_, initial_host, _) = parse_url_host_port(&prepared.url)?;
    let mut current_url = prepared.url.clone();
    let mut validated_chain: Vec<(String, Vec<IpAddr>)> = Vec::new();
    let payload_bytes = serde_json::to_vec(&prepared.body).unwrap_or_default();

    for hop_idx in 0..=(policy.max_redirects + 1) {
        if hop_idx > policy.max_redirects {
            return Err(ProviderError::OutboundDenied(format!(
                "too many redirects (max {})",
                policy.max_redirects
            )));
        }

        let (_scheme, host, port) = parse_url_host_port(&current_url)?;
        let ips = resolve_ips_strict(&host, port).await?;

        validated_chain.push((current_url.clone(), ips.clone()));
        let chain_refs: Vec<(&str, &[IpAddr])> = validated_chain
            .iter()
            .map(|(u, ip_list)| (u.as_str(), ip_list.as_slice()))
            .collect();
        validate_redirect_chain(&chain_refs, policy).map_err(map_outbound_err)?;

        let client = crate::ai_models::build_pinned_http_client(&host, port, &ips, timeout)
            .map_err(|e| ProviderError::OutboundDenied(scrub_message(&e, api_key)))?;

        let mut req_builder = client
            .post(&current_url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(payload_bytes.clone());
        if host.eq_ignore_ascii_case(&initial_host) {
            for (k, v) in &prepared.headers {
                req_builder = req_builder.header(k.as_str(), v.as_str());
            }
        }

        let resp = match req_builder.send().await {
            Ok(r) => r,
            Err(e) => {
                return Ok(SendOutcome::TransportError {
                    target_host: initial_host,
                    message: scrub_message(&e.to_string(), api_key),
                });
            }
        };

        let status = resp.status();
        if status.is_redirection() {
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    ProviderError::OutboundDenied("redirect missing Location header".to_owned())
                })?;
            current_url = resolve_redirect_url(&current_url, loc)?;
            continue;
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let body = match resp.bytes().await {
            Ok(b) => b.to_vec(),
            Err(e) => {
                return Ok(SendOutcome::TransportError {
                    target_host: initial_host,
                    message: scrub_message(&e.to_string(), api_key),
                });
            }
        };

        return Ok(SendOutcome::Response {
            status: status.as_u16(),
            content_type,
            body,
            target_host: initial_host,
        });
    }

    Err(ProviderError::OutboundDenied(format!(
        "too many redirects (max {})",
        policy.max_redirects
    )))
}

/// Run a synthetic-only connection test against a configured model provider.
pub async fn run_connection_test(
    adapter_kind: &str,
    cfg: &ProviderRequestConfig<'_>,
    policy: &OutboundPolicy,
) -> Result<ConnectionTestResult, ProviderError> {
    let adapter = resolve_adapter(adapter_kind)?;
    let prepared = adapter
        .build_probe_request(cfg, ProbeKind::Connection)
        .ok_or_else(|| {
            ProviderError::UnsupportedAdapter(format!(
                "adapter {} does not support connection test",
                adapter.kind().as_str()
            ))
        })?;

    let started = Instant::now();
    let outcome = send_validated_post(policy, &prepared, cfg.api_key, cfg.timeout_ms).await?;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    match outcome {
        SendOutcome::TransportError {
            target_host,
            message,
        } => Ok(ConnectionTestResult {
            ok: false,
            adapter_kind: adapter.kind().as_str().to_owned(),
            target_host,
            latency_ms,
            synthetic_only: true,
            message,
        }),
        SendOutcome::Response {
            status,
            content_type,
            body,
            target_host,
        } => match adapter.evaluate_probe_response(
            ProbeKind::Connection,
            status,
            &content_type,
            &body,
        ) {
            Ok(()) => Ok(ConnectionTestResult {
                ok: true,
                adapter_kind: adapter.kind().as_str().to_owned(),
                target_host,
                latency_ms,
                synthetic_only: true,
                message: "synthetic connection verified".to_owned(),
            }),
            Err(reason) => Ok(ConnectionTestResult {
                ok: false,
                adapter_kind: adapter.kind().as_str().to_owned(),
                target_host,
                latency_ms,
                synthetic_only: true,
                message: scrub_message(&reason, cfg.api_key),
            }),
        },
    }
}

/// Probe all 5 model capabilities (`streaming`, `structured_output`, `tools`, `vision`, `embedding`)
/// using strictly synthetic payloads.
pub async fn probe_model_capabilities(
    adapter_kind: &str,
    cfg: &ProviderRequestConfig<'_>,
    policy: &OutboundPolicy,
) -> Result<ModelCapabilities, ProviderError> {
    let adapter = resolve_adapter(adapter_kind)?;
    let mut diagnostics: BTreeMap<String, String> = BTreeMap::new();

    let probes = [
        ("streaming", ProbeKind::Streaming),
        ("structured_output", ProbeKind::StructuredOutput),
        ("tools", ProbeKind::Tools),
        ("vision", ProbeKind::Vision),
        ("embedding", ProbeKind::Embedding),
    ];

    let mut streaming = false;
    let mut structured_output = false;
    let mut tools = false;
    let mut vision = false;
    let mut embedding = false;

    for (key, kind) in probes {
        let Some(prepared) = adapter.build_probe_request(cfg, kind) else {
            diagnostics.insert(
                key.to_owned(),
                format!(
                    "unsupported_by_adapter: {} does not expose native {key} endpoint",
                    adapter.kind().as_str()
                ),
            );
            continue;
        };

        let outcome = send_validated_post(policy, &prepared, cfg.api_key, cfg.timeout_ms).await?;
        let supported = match outcome {
            SendOutcome::TransportError { message, .. } => {
                diagnostics.insert(key.to_owned(), format!("transport_error: {message}"));
                false
            }
            SendOutcome::Response {
                status,
                content_type,
                body,
                ..
            } => match adapter.evaluate_probe_response(kind, status, &content_type, &body) {
                Ok(()) => {
                    diagnostics.insert(key.to_owned(), "supported".to_owned());
                    true
                }
                Err(reason) => {
                    diagnostics.insert(
                        key.to_owned(),
                        format!("unsupported: {}", scrub_message(&reason, cfg.api_key)),
                    );
                    false
                }
            },
        };

        match kind {
            ProbeKind::Streaming => streaming = supported,
            ProbeKind::StructuredOutput => structured_output = supported,
            ProbeKind::Tools => tools = supported,
            ProbeKind::Vision => vision = supported,
            ProbeKind::Embedding => embedding = supported,
            ProbeKind::Connection => {}
        }
    }

    Ok(ModelCapabilities {
        streaming,
        structured_output,
        tools,
        vision,
        embedding,
        text_assist_only: !tools,
        in_app_weights: false,
        probed_at_ms: now_ms(),
        diagnostics,
    })
}
