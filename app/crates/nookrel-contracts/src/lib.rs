//! Nookrel shared contracts, error taxonomy, stable identifiers, and i18n keys.
//!
//! Boundary: this crate MUST NOT depend on any Web framework, HTTP client,
//! database driver, or OS I/O runtime.

pub mod api;
pub mod backup;
pub mod ops;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;
use uuid::Uuid;

/// Supported UI and API locales (PRD 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Locale {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
}

impl Locale {
    pub const DEFAULT: Self = Self::ZhCn;

    pub fn as_tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
        }
    }

    pub fn parse_supported(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Parse single tag or RFC 9110 Accept-Language weighted list (e.g. "en-US,zh-CN;q=0.9").
        let mut best: Option<(f32, usize, Self)> = None;
        for (idx, part) in trimmed.split(',').enumerate() {
            let mut segs = part.split(';');
            let raw_tag = segs.next().unwrap_or("").trim();
            if raw_tag.is_empty() {
                continue;
            }
            let mut q = 1.0_f32;
            let mut valid_q = true;
            for param in segs {
                let p = param.trim();
                if let Some(val) = p.strip_prefix("q=").or_else(|| p.strip_prefix("Q=")) {
                    match val.trim().parse::<f32>() {
                        Ok(v) if (0.0..=1.0).contains(&v) => q = v,
                        _ => valid_q = false,
                    }
                }
            }
            if !valid_q || q <= 0.0 {
                continue;
            }
            let lower = raw_tag.to_ascii_lowercase();
            let matched =
                if lower == "zh" || lower == "zh-cn" || lower == "zh-hans" || lower == "zh-hans-cn"
                {
                    Some(Self::ZhCn)
                } else if lower == "en"
                    || (lower.starts_with("en-")
                        && lower.len() >= 5
                        && lower[3..]
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && lower[3..].len() <= 3)
                {
                    Some(Self::En)
                } else {
                    None
                };
            if let Some(loc) = matched {
                let replace = match best {
                    None => true,
                    Some((bq, bidx, _)) => q > bq || (q == bq && idx < bidx),
                };
                if replace {
                    best = Some((q, idx, loc));
                }
            }
        }
        best.map(|(_, _, loc)| loc)
    }
}

/// Stable contract error codes that never vary across languages (PRD 2.3).
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContractError {
    #[error("validation failed: {message_id}")]
    Validation { message_id: String },
    #[error("unauthorized: {message_id}")]
    Unauthorized { message_id: String },
    #[error("forbidden: {message_id}")]
    Forbidden { message_id: String },
    #[error("not found: {message_id}")]
    NotFound { message_id: String },
    #[error("conflict: {message_id}")]
    Conflict { message_id: String },
}

/// Minimal health contract shared across backend and frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthSnapshot {
    pub request_id: Uuid,
    pub status: String,
    pub default_locale: Locale,
    pub checked_at_rfc3339: String,
}

impl HealthSnapshot {
    pub fn ok_now() -> Self {
        let checked_at_rfc3339 = OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned());
        Self {
            request_id: Uuid::new_v4(),
            status: "ok".to_owned(),
            default_locale: Locale::DEFAULT,
            checked_at_rfc3339,
        }
    }
}

/// Format an integer using standard 3-digit grouping for supported locales (`zh-CN` and `en`).
pub fn format_integer(_locale: Locale, value: i64) -> String {
    let abs_digits = i128::from(value).unsigned_abs().to_string();
    let len = abs_digits.len();
    let mut out = String::with_capacity(len + len / 3 + 1);
    if value < 0 {
        out.push('-');
    }
    for (idx, ch) in abs_digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_locale_is_zh_cn() {
        assert_eq!(Locale::DEFAULT, Locale::ZhCn);
        assert_eq!(Locale::parse_supported("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse_supported("en"), Some(Locale::En));
        assert_eq!(Locale::parse_supported("en-US"), Some(Locale::En));
        assert_eq!(Locale::parse_supported("en-invalid"), None);
        assert_eq!(
            Locale::parse_supported("zh-CN,en;q=0.9"),
            Some(Locale::ZhCn)
        );
        assert_eq!(
            Locale::parse_supported("en-US;q=0.8,zh-CN;q=0.9"),
            Some(Locale::ZhCn)
        );
        assert_eq!(
            Locale::parse_supported("en-US;q=0,zh-CN;q=0.5"),
            Some(Locale::ZhCn)
        );
        assert_eq!(Locale::parse_supported("fr"), None);
        assert_eq!(format_integer(Locale::En, 0), "0");
        assert_eq!(format_integer(Locale::ZhCn, 1_234_567), "1,234,567");
        assert_eq!(format_integer(Locale::En, -98_765), "-98,765");
        assert_eq!(
            format_integer(Locale::En, i64::MIN),
            "-9,223,372,036,854,775,808"
        );
    }
}
