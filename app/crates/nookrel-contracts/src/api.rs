//! Shared API error taxonomy, bilingual formatting, input validation,
//! cursor pagination, and version-conflict responses (T010).

use crate::Locale;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Stable machine-readable error codes (never change across languages, PRD 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    ValidationError,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    VersionConflict,
    RateLimited,
    ExternalTargetDenied,
    InternalError,
}

impl ErrorCode {
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::RateLimited | Self::InternalError)
    }

    pub fn http_status(self) -> u16 {
        match self {
            Self::ValidationError => 400,
            Self::Unauthorized => 401,
            Self::Forbidden | Self::ExternalTargetDenied => 403,
            Self::NotFound => 404,
            Self::Conflict | Self::VersionConflict => 409,
            Self::RateLimited => 429,
            Self::InternalError => 500,
        }
    }
}

/// Canonical JSON error envelope shared between Rust backend and TypeScript frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ApiErrorResponse {
    pub code: ErrorCode,
    pub message_id: String,
    pub message: String,
    pub retryable: bool,
    pub request_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<i64>,
}

/// PRD 2.3 fallback order: explicit request language -> actor preference -> zh-CN.
pub fn resolve_locale(request_lang: Option<&str>, actor_pref: Option<Locale>) -> Locale {
    if let Some(raw) = request_lang
        && let Some(parsed) = Locale::parse_supported(raw)
    {
        return parsed;
    }
    actor_pref.unwrap_or(Locale::DEFAULT)
}

/// Format a localized human-readable error message without changing error code or schema.
pub fn localized_error_text(locale: Locale, code: ErrorCode) -> &'static str {
    match (locale, code) {
        (Locale::ZhCn, ErrorCode::ValidationError) => "输入参数校验失败",
        (Locale::En, ErrorCode::ValidationError) => "Input validation failed",
        (Locale::ZhCn, ErrorCode::Unauthorized) => "未认证或会话已失效",
        (Locale::En, ErrorCode::Unauthorized) => "Authentication required or session expired",
        (Locale::ZhCn, ErrorCode::Forbidden) => "没有权限执行此操作",
        (Locale::En, ErrorCode::Forbidden) => "Permission denied",
        (Locale::ZhCn, ErrorCode::NotFound) => "请求的资源不存在",
        (Locale::En, ErrorCode::NotFound) => "Requested resource not found",
        (Locale::ZhCn, ErrorCode::Conflict) => "请求与当前状态冲突",
        (Locale::En, ErrorCode::Conflict) => "Request conflicts with current state",
        (Locale::ZhCn, ErrorCode::VersionConflict) => "数据版本已变更，请刷新后重试",
        (Locale::En, ErrorCode::VersionConflict) => {
            "Resource version conflict; reload before retrying"
        }
        (Locale::ZhCn, ErrorCode::RateLimited) => "请求过于频繁，请稍后重试",
        (Locale::En, ErrorCode::RateLimited) => "Rate limit exceeded; retry later",
        (Locale::ZhCn, ErrorCode::ExternalTargetDenied) => "外部连接目标未获授权或被安全策略拒绝",
        (Locale::En, ErrorCode::ExternalTargetDenied) => {
            "Outbound target is not authorized or blocked by policy"
        }
        (Locale::ZhCn, ErrorCode::InternalError) => "服务内部错误，请稍后重试",
        (Locale::En, ErrorCode::InternalError) => "Internal server error; please retry later",
    }
}

impl ApiErrorResponse {
    pub fn build(
        locale: Locale,
        code: ErrorCode,
        message_id: impl Into<String>,
        request_id: Uuid,
        current_version: Option<i64>,
    ) -> Self {
        Self {
            code,
            message_id: message_id.into(),
            message: localized_error_text(locale, code).to_owned(),
            retryable: code.is_retryable(),
            request_id,
            current_version,
        }
    }
}

/// Stable cursor-paginated response envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<i64>,
    pub has_more: bool,
}

/// Validate page limit (1..=100).
pub fn validate_page_limit(limit: usize) -> Result<usize, ErrorCode> {
    if limit == 0 || limit > 100 {
        return Err(ErrorCode::ValidationError);
    }
    Ok(limit)
}

/// Validate an idempotency key (1..=128 printable non-whitespace ASCII characters).
pub fn validate_idempotency_key(key: &str) -> Result<&str, ErrorCode> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .bytes()
            .all(|b| b.is_ascii_graphic())
    {
        return Err(ErrorCode::ValidationError);
    }
    Ok(key)
}
