#![allow(clippy::too_many_arguments)]

//! Structured Data Table field validation, canonicalization, formatting, aggregation,
//! option lifecycle, authorized references, constraints, type conversion, dependency registry,
//! and sensitive column policy (T061–T064, PRD §7.2 & §13.4).
//!
//! Zero new crate dependencies: uses only crates already in `nookrel-adapters/Cargo.toml`
//! (`rusqlite`, `serde`, `serde_json`, `time`, `std`).
//!
//! Integration notes:
//! - Place this file at `app/crates/nookrel-adapters/src/table_fields.rs` and declare
//!   `pub mod table_fields;` in `app/crates/nookrel-adapters/src/lib.rs`.
//! - Append Migration 33 (`MIGRATION_V033_NAME`, `MIGRATION_V033_SQL`) to `MIGRATIONS` in `db.rs`.
//! - Wire hooks into `TableService` (`tables.rs`) and routes into `table_api.rs` per `integration_plan.md`.

use crate::tables::{FieldDef, TableError};
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime};

/// Migration V033 metadata to append to `db::MIGRATIONS` for T064.
pub const MIGRATION_V033_VERSION: u32 = 33;
pub const MIGRATION_V033_NAME: &str = "033_table_field_constraints_and_deps";
pub const MIGRATION_V033_SQL: &str = "
    ALTER TABLE tbl_typed_indexes ADD COLUMN unique_key TEXT;
    CREATE UNIQUE INDEX IF NOT EXISTS idx_tbl_typed_unique
        ON tbl_typed_indexes(table_id, field_id, unique_key)
        WHERE unique_key IS NOT NULL;

    CREATE TABLE IF NOT EXISTS tbl_field_dependencies (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        dep_uid TEXT NOT NULL UNIQUE,
        table_id INTEGER NOT NULL REFERENCES tbl_tables(id) ON DELETE CASCADE,
        field_uid TEXT NOT NULL,
        consumer_kind TEXT NOT NULL CHECK (consumer_kind IN (
            'view_filter', 'view_sort', 'view_group', 'view_column',
            'relation', 'lookup', 'rollup', 'formula',
            'automation', 'form', 'kanban', 'calendar', 'gallery'
        )),
        consumer_uid TEXT NOT NULL,
        consumer_name TEXT NOT NULL DEFAULT '',
        detail_json TEXT NOT NULL DEFAULT '{}',
        created_at_ms INTEGER NOT NULL,
        UNIQUE(table_id, field_uid, consumer_kind, consumer_uid)
    );
    CREATE INDEX IF NOT EXISTS idx_tbl_field_deps_field
        ON tbl_field_dependencies(table_id, field_uid);
    CREATE INDEX IF NOT EXISTS idx_tbl_field_deps_consumer
        ON tbl_field_dependencies(consumer_kind, consumer_uid);
";

const MAX_DECIMAL_SCALE: u32 = 12;
const MAX_CURRENCY_SCALE: u32 = 6;
const MAX_PERCENT_SCALE: u32 = 6;
const MAX_TEXT_CHARS: usize = 65_536;
const MAX_PREVIEW_SAMPLES: usize = 25;

// ============================================================================
// Exact Fixed-Point Decimal Arithmetic (zero float error, zero extra crates)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoundingMode {
    /// Round half away from zero (standard commercial/financial half-up: 2.5 -> 3, -2.5 -> -3).
    #[default]
    HalfUp,
    /// Round half to even (banker's rounding: 2.5 -> 2, 3.5 -> 4, -2.5 -> -2).
    HalfEven,
    /// Round toward negative infinity (1.2 -> 1, -1.2 -> -2).
    Floor,
    /// Round toward positive infinity (1.2 -> 2, -1.2 -> -1).
    Ceil,
}

impl RoundingMode {
    pub fn from_config(cfg: &Value) -> Self {
        match cfg.get("rounding").and_then(Value::as_str) {
            Some("half_even") => Self::HalfEven,
            Some("floor") => Self::Floor,
            Some("ceil") => Self::Ceil,
            _ => Self::HalfUp,
        }
    }
}

/// Exact base-10 fixed-point number represented as `mantissa * 10^(-scale)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedDecimal {
    pub mantissa: i128,
    pub scale: u32,
}

fn pow10_i128(exp: u32) -> Result<i128, TableError> {
    if exp > 38 {
        return Err(TableError::Validation(
            "table.field.number_overflow".to_owned(),
        ));
    }
    10i128
        .checked_pow(exp)
        .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))
}

impl FixedDecimal {
    pub const fn zero(scale: u32) -> Self {
        Self { mantissa: 0, scale }
    }

    pub const fn is_negative(&self) -> bool {
        self.mantissa < 0
    }

    /// Parse exact base-10 decimal string (supports optional sign, decimal point, and `e`/`E` exponent).
    pub fn parse(raw: &str) -> Result<Self, TableError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(TableError::Validation(
                "table.field.number_invalid".to_owned(),
            ));
        }

        // Split optional scientific exponent
        let (mant_part, exp_shift): (&str, i32) = if let Some(idx) = s.find(['e', 'E']) {
            let (base, exp_str) = s.split_at(idx);
            let exp_val: i32 = exp_str[1..]
                .parse()
                .map_err(|_| TableError::Validation("table.field.number_invalid".to_owned()))?;
            if !(-24..=24).contains(&exp_val) {
                return Err(TableError::Validation(
                    "table.field.number_overflow".to_owned(),
                ));
            }
            (base, exp_val)
        } else {
            (s, 0)
        };

        let (neg, unsigned) = if let Some(rest) = mant_part.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = mant_part.strip_prefix('+') {
            (false, rest)
        } else {
            (false, mant_part)
        };

        if unsigned.is_empty() {
            return Err(TableError::Validation(
                "table.field.number_invalid".to_owned(),
            ));
        }

        let mut parts = unsigned.split('.');
        let int_str = parts.next().unwrap_or("");
        let frac_str = parts.next();
        if parts.next().is_some() {
            return Err(TableError::Validation(
                "table.field.number_invalid".to_owned(),
            ));
        }
        let frac_part = frac_str.unwrap_or("");
        if int_str.is_empty() && frac_part.is_empty() {
            return Err(TableError::Validation(
                "table.field.number_invalid".to_owned(),
            ));
        }
        if !int_str.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(TableError::Validation(
                "table.field.number_invalid".to_owned(),
            ));
        }

        let mut acc: i128 = 0;
        for b in int_str.bytes().chain(frac_part.bytes()) {
            let d = i128::from(b - b'0');
            acc = acc
                .checked_mul(10)
                .and_then(|v| v.checked_add(d))
                .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;
        }
        let signed = if neg && acc != 0 {
            acc.checked_neg()
                .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?
        } else {
            acc
        };

        let raw_scale = frac_part.len() as i32 - exp_shift;
        if raw_scale < 0 {
            let mult = pow10_i128((-raw_scale) as u32)?;
            let mantissa = signed
                .checked_mul(mult)
                .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;
            Ok(Self { mantissa, scale: 0 })
        } else if raw_scale > 24 {
            Err(TableError::Validation(
                "table.field.number_precision_exceeded".to_owned(),
            ))
        } else {
            Ok(Self {
                mantissa: signed,
                scale: raw_scale as u32,
            })
        }
    }

    pub fn from_json_value(val: &Value) -> Result<Self, TableError> {
        match val {
            Value::String(s) => Self::parse(s),
            Value::Number(n) => Self::parse(&n.to_string()),
            _ => Err(TableError::Validation(
                "table.field.number_invalid".to_owned(),
            )),
        }
    }

    /// Rescale to `target_scale` using exact integer arithmetic and the requested `RoundingMode`.
    pub fn rescale(self, target_scale: u32, mode: RoundingMode) -> Result<Self, TableError> {
        if self.scale == target_scale {
            return Ok(self);
        }
        if target_scale > self.scale {
            let diff = target_scale - self.scale;
            let mult = pow10_i128(diff)?;
            let mantissa = self
                .mantissa
                .checked_mul(mult)
                .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;
            return Ok(Self {
                mantissa,
                scale: target_scale,
            });
        }

        let diff = self.scale - target_scale;
        let divisor = pow10_i128(diff)?;
        let q = self.mantissa / divisor;
        let rem = self.mantissa % divisor; // same sign as self.mantissa
        if rem == 0 {
            return Ok(Self {
                mantissa: q,
                scale: target_scale,
            });
        }

        let neg = self.mantissa < 0;
        let abs_rem = rem.unsigned_abs();
        let abs_div = divisor.unsigned_abs();
        let twice_rem = abs_rem
            .checked_mul(2)
            .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;

        let adjust: i128 = match mode {
            RoundingMode::HalfUp => {
                if twice_rem >= abs_div {
                    if neg { -1 } else { 1 }
                } else {
                    0
                }
            }
            RoundingMode::HalfEven => {
                if twice_rem > abs_div {
                    if neg { -1 } else { 1 }
                } else if twice_rem == abs_div {
                    if q.unsigned_abs() % 2 == 1 {
                        if neg { -1 } else { 1 }
                    } else {
                        0
                    }
                } else {
                    0
                }
            }
            RoundingMode::Floor => {
                if neg {
                    -1
                } else {
                    0
                }
            }
            RoundingMode::Ceil => {
                if !neg {
                    1
                } else {
                    0
                }
            }
        };

        let mantissa = q
            .checked_add(adjust)
            .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;
        Ok(Self {
            mantissa,
            scale: target_scale,
        })
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self, TableError> {
        let target = self.scale.max(rhs.scale);
        let a = self.rescale(target, RoundingMode::HalfUp)?;
        let b = rhs.rescale(target, RoundingMode::HalfUp)?;
        let mantissa = a
            .mantissa
            .checked_add(b.mantissa)
            .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;
        Ok(Self {
            mantissa,
            scale: target,
        })
    }

    pub fn checked_mul_rescaled(
        self,
        rhs: Self,
        target_scale: u32,
        mode: RoundingMode,
    ) -> Result<Self, TableError> {
        let prod = self
            .mantissa
            .checked_mul(rhs.mantissa)
            .ok_or_else(|| TableError::Validation("table.field.number_overflow".to_owned()))?;
        let combined = Self {
            mantissa: prod,
            scale: self.scale + rhs.scale,
        };
        combined.rescale(target_scale, mode)
    }

    pub fn checked_cmp(self, rhs: Self) -> Result<std::cmp::Ordering, TableError> {
        let target = self.scale.max(rhs.scale);
        let a = self.rescale(target, RoundingMode::HalfUp)?;
        let b = rhs.rescale(target, RoundingMode::HalfUp)?;
        Ok(a.mantissa.cmp(&b.mantissa))
    }

    /// Exact canonical fixed-point decimal string with `self.scale` fractional digits.
    pub fn to_canonical_string(self) -> String {
        if self.mantissa == 0 {
            if self.scale == 0 {
                return "0".to_owned();
            }
            return format!("0.{}", "0".repeat(self.scale as usize));
        }
        let neg = self.mantissa < 0;
        let digits = self.mantissa.unsigned_abs().to_string();
        let scale = self.scale as usize;
        let mut out = String::with_capacity(digits.len() + scale + 3);
        if neg {
            out.push('-');
        }
        if scale == 0 {
            out.push_str(&digits);
        } else if digits.len() <= scale {
            out.push_str("0.");
            for _ in 0..(scale - digits.len()) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let split = digits.len() - scale;
            out.push_str(&digits[..split]);
            out.push('.');
            out.push_str(&digits[split..]);
        }
        out
    }

    /// Lossy `f64` conversion ONLY for `tbl_typed_indexes.num_val` auxiliary sorting index.
    pub fn to_f64_lossy(self) -> Option<f64> {
        self.to_canonical_string().parse::<f64>().ok()
    }
}

impl fmt::Display for FixedDecimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_canonical_string())
    }
}

// ============================================================================
// T061: Currency Canonical Value & Grouped Aggregation (no silent FX mixing)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyValue {
    pub amount: String,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyAggregateResult {
    /// Exact fixed-point sum per ISO-4217 currency code.
    pub sums_by_currency: BTreeMap<String, String>,
    /// Populated only when all values share 1 currency OR when explicit FX rates + target currency are provided.
    pub grand_total: Option<CurrencyValue>,
    /// True when multiple distinct currencies are present.
    pub mixed_currencies: bool,
    /// Populated when cross-currency grand total was requested without FX rates.
    pub error_code: Option<String>,
}

pub fn validate_currency_code(code: &str) -> Result<String, TableError> {
    let clean = code.trim().to_ascii_uppercase();
    if clean.len() == 3 && clean.bytes().all(|b| b.is_ascii_uppercase()) {
        Ok(clean)
    } else {
        Err(TableError::Validation(
            "table.currency.invalid_code".to_owned(),
        ))
    }
}

/// Aggregate currency cell values with exact decimal arithmetic.
///
/// Rules (PRD §7.2, T061):
/// - Groups sums by currency code (`sums_by_currency`).
/// - If a single currency is present, `grand_total` is that exact currency sum.
/// - If multiple currencies are present and `target_currency` + `fx_rates` are NOT fully configured:
///   - When `require_single_total == true`: returns `Err(TableError::Validation("table.currency.mixed_currency_sum_forbidden"))`.
///   - When `require_single_total == false`: returns grouped `sums_by_currency` with `grand_total = None`,
///     `mixed_currencies = true`, and `error_code = Some("table.currency.mixed_currency_sum_forbidden")`.
pub fn aggregate_currency_values(
    values: &[Value],
    field_config: &Value,
    target_currency: Option<&str>,
    require_single_total: bool,
) -> Result<CurrencyAggregateResult, TableError> {
    let scale = config_u32(field_config, "scale", 2).min(MAX_CURRENCY_SCALE);
    let rounding = RoundingMode::from_config(field_config);
    let mut totals: BTreeMap<String, FixedDecimal> = BTreeMap::new();

    for val in values {
        if val.is_null() {
            continue;
        }
        let parsed = parse_currency_cell(val, field_config)?;
        let dec = FixedDecimal::parse(&parsed.amount)?.rescale(scale, rounding)?;
        let entry = totals
            .entry(parsed.currency)
            .or_insert_with(|| FixedDecimal::zero(scale));
        *entry = entry.checked_add(dec)?;
    }

    let sums_by_currency: BTreeMap<String, String> = totals
        .iter()
        .map(|(ccy, dec)| (ccy.clone(), dec.to_canonical_string()))
        .collect();

    if totals.is_empty() {
        return Ok(CurrencyAggregateResult {
            sums_by_currency,
            grand_total: None,
            mixed_currencies: false,
            error_code: None,
        });
    }

    if totals.len() == 1 {
        let (ccy, dec) = totals.into_iter().next().unwrap();
        return Ok(CurrencyAggregateResult {
            sums_by_currency,
            grand_total: Some(CurrencyValue {
                amount: dec.to_canonical_string(),
                currency: ccy,
            }),
            mixed_currencies: false,
            error_code: None,
        });
    }

    // Multiple currencies present: only allow grand total if target_currency & complete FX rates are configured.
    let fx_map = field_config.get("fx_rates").and_then(Value::as_object);
    if let (Some(tgt_raw), Some(fx)) = (target_currency, fx_map) {
        let tgt = validate_currency_code(tgt_raw)?;
        let mut combined = FixedDecimal::zero(scale);
        let mut all_rates_present = true;
        for (ccy, amount) in &totals {
            if ccy == &tgt {
                combined = combined.checked_add(*amount)?;
                continue;
            }
            let key = format!("{ccy}->{tgt}");
            if let Some(rate_val) = fx.get(&key) {
                let rate = FixedDecimal::from_json_value(rate_val)?;
                if rate.mantissa <= 0 {
                    return Err(TableError::Validation(
                        "table.currency.invalid_fx_rate".to_owned(),
                    ));
                }
                let converted = amount.checked_mul_rescaled(rate, scale, rounding)?;
                combined = combined.checked_add(converted)?;
            } else {
                all_rates_present = false;
                break;
            }
        }
        if all_rates_present {
            return Ok(CurrencyAggregateResult {
                sums_by_currency,
                grand_total: Some(CurrencyValue {
                    amount: combined.to_canonical_string(),
                    currency: tgt,
                }),
                mixed_currencies: true,
                error_code: None,
            });
        }
    }

    if require_single_total {
        return Err(TableError::Validation(
            "table.currency.mixed_currency_sum_forbidden".to_owned(),
        ));
    }
    Ok(CurrencyAggregateResult {
        sums_by_currency,
        grand_total: None,
        mixed_currencies: true,
        error_code: Some("table.currency.mixed_currency_sum_forbidden".to_owned()),
    })
}

fn parse_currency_cell(val: &Value, config: &Value) -> Result<CurrencyValue, TableError> {
    let default_ccy = config
        .get("default_currency")
        .and_then(Value::as_str)
        .unwrap_or("CNY");
    let scale = config_u32(config, "scale", 2).min(MAX_CURRENCY_SCALE);
    let rounding = RoundingMode::from_config(config);

    let (raw_dec, raw_ccy) = match val {
        Value::Object(obj) => {
            let amt_val = obj.get("amount").ok_or_else(|| {
                TableError::Validation("table.currency.amount_required".to_owned())
            })?;
            let dec = FixedDecimal::from_json_value(amt_val)?;
            let ccy = obj
                .get("currency")
                .and_then(Value::as_str)
                .unwrap_or(default_ccy);
            (dec, ccy)
        }
        Value::String(s) => (FixedDecimal::parse(s)?, default_ccy),
        Value::Number(n) => (FixedDecimal::parse(&n.to_string())?, default_ccy),
        _ => return Err(TableError::Validation("table.currency.invalid".to_owned())),
    };

    let ccy = validate_currency_code(raw_ccy)?;
    if let Some(allowed) = config.get("allowed_currencies").and_then(Value::as_array)
        && !allowed.is_empty()
    {
        let ok = allowed
            .iter()
            .filter_map(Value::as_str)
            .any(|a| a.eq_ignore_ascii_case(&ccy));
        if !ok {
            return Err(TableError::Validation(
                "table.currency.not_allowed".to_owned(),
            ));
        }
    }

    let rounded = raw_dec.rescale(scale, rounding)?;
    check_decimal_bounds(rounded, config, "table.currency")?;
    Ok(CurrencyValue {
        amount: rounded.to_canonical_string(),
        currency: ccy,
    })
}

// ============================================================================
// T062: Select / Status Options Lifecycle & Timezone-Invariant Date / Duration
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectOption {
    #[serde(default)]
    pub id: String,
    pub label: String,
    #[serde(default = "default_option_color")]
    pub color: String,
    #[serde(default)]
    pub order: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

fn default_option_color() -> String {
    "#2563eb".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptionImpactPreview {
    pub field_uid: String,
    pub option_id: String,
    pub option_label: String,
    pub affected_record_count: i64,
    pub sample_record_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptionMutationResult {
    pub field_uid: String,
    pub affected_record_count: i64,
    pub schema_version: i64,
    pub options: Vec<SelectOption>,
}

fn new_uid(prefix: &str) -> String {
    let mut buf = [0u8; 6];
    let _ = crate::fill_random(&mut buf);
    let mut out = String::with_capacity(prefix.len() + 13);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Normalize `config.options` for `status`, `single_select`, `multi_select`, assigning stable `opt_...` IDs.
pub fn normalize_select_config(field_type: &str, config: &mut Value) -> Result<(), TableError> {
    if !matches!(field_type, "status" | "single_select" | "multi_select") {
        return Ok(());
    }
    if !config.is_object() {
        *config = Value::Object(Map::new());
    }
    let obj = config.as_object_mut().unwrap();
    let raw_opts = obj
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut seen_ids = HashSet::new();
    let mut normalized: Vec<SelectOption> = Vec::with_capacity(raw_opts.len());
    for (idx, item) in raw_opts.into_iter().enumerate() {
        let mut opt: SelectOption = serde_json::from_value(item)
            .map_err(|_| TableError::Validation("table.field.option_invalid".to_owned()))?;
        opt.label = opt.label.trim().to_owned();
        if opt.label.is_empty() || opt.label.chars().count() > 100 {
            return Err(TableError::Validation(
                "table.field.option_label_invalid".to_owned(),
            ));
        }
        if opt.id.trim().is_empty() {
            opt.id = new_uid("opt");
        } else {
            opt.id = opt.id.trim().to_owned();
        }
        if !seen_ids.insert(opt.id.clone()) {
            return Err(TableError::Validation(
                "table.field.option_id_duplicate".to_owned(),
            ));
        }
        if opt.color.trim().is_empty() {
            opt.color = default_option_color();
        }
        if opt.order == 0 && idx > 0 {
            opt.order = idx as i64;
        }
        normalized.push(opt);
    }
    normalized.sort_by_key(|o| o.order);
    obj.insert(
        "options".to_owned(),
        serde_json::to_value(&normalized).unwrap_or_else(|_| Value::Array(Vec::new())),
    );
    Ok(())
}

pub fn extract_select_options(config: &Value) -> Vec<SelectOption> {
    config
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<SelectOption>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Pure calendar date `YYYY-MM-DD` (timezone-invariant: rejects timestamps/offsets).
pub fn validate_pure_date(raw: &str) -> Result<String, TableError> {
    let s = raw.trim();
    if s.len() != 10 {
        return Err(TableError::Validation(
            "table.field.date_invalid".to_owned(),
        ));
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return Err(TableError::Validation(
            "table.field.date_invalid".to_owned(),
        ));
    }
    let year: i32 = s[0..4]
        .parse()
        .map_err(|_| TableError::Validation("table.field.date_invalid".to_owned()))?;
    let month_num: u8 = s[5..7]
        .parse()
        .map_err(|_| TableError::Validation("table.field.date_invalid".to_owned()))?;
    let day: u8 = s[8..10]
        .parse()
        .map_err(|_| TableError::Validation("table.field.date_invalid".to_owned()))?;
    if !(1..=9999).contains(&year) {
        return Err(TableError::Validation(
            "table.field.date_invalid".to_owned(),
        ));
    }
    let month = Month::try_from(month_num)
        .map_err(|_| TableError::Validation("table.field.date_invalid".to_owned()))?;
    let _ = Date::from_calendar_date(year, month, day)
        .map_err(|_| TableError::Validation("table.field.date_invalid".to_owned()))?;
    Ok(s.to_owned())
}

/// Render a pure calendar date for any viewer timezone — invariant across all timezones (T062).
pub fn format_pure_date_for_timezone<'a>(canonical_date: &'a str, _viewer_tz: &str) -> &'a str {
    canonical_date
}

/// Validate RFC3339 datetime string with explicit timezone offset (`Z` or `±HH:MM`).
pub fn validate_datetime_rfc3339(raw: &str) -> Result<(String, i64), TableError> {
    let s = raw.trim();
    if !s.contains('T') && !s.contains('t') {
        return Err(TableError::Validation(
            "table.field.datetime_invalid".to_owned(),
        ));
    }
    let normalized = s.replace('t', "T").replace('z', "Z");
    let dt = OffsetDateTime::parse(&normalized, &Rfc3339)
        .map_err(|_| TableError::Validation("table.field.datetime_invalid".to_owned()))?;
    let ts_ms = (dt.unix_timestamp_nanos() / 1_000_000) as i64;
    Ok((normalized, ts_ms))
}

/// Parse non-negative duration into integer seconds.
/// Accepts integer seconds, `"HH:MM:SS"`, `"MM:SS"`, or `"1h30m20s"`.
pub fn parse_duration_seconds(val: &Value) -> Result<i64, TableError> {
    match val {
        Value::Number(n) => {
            let secs = n
                .as_i64()
                .ok_or_else(|| TableError::Validation("table.field.duration_invalid".to_owned()))?;
            if secs < 0 {
                return Err(TableError::Validation(
                    "table.field.duration_negative".to_owned(),
                ));
            }
            Ok(secs)
        }
        Value::String(raw) => {
            let s = raw.trim();
            if s.is_empty() {
                return Err(TableError::Validation(
                    "table.field.duration_invalid".to_owned(),
                ));
            }
            if s.starts_with('-') {
                return Err(TableError::Validation(
                    "table.field.duration_negative".to_owned(),
                ));
            }
            // Plain integer string
            if s.bytes().all(|b| b.is_ascii_digit()) {
                return s.parse::<i64>().map_err(|_| {
                    TableError::Validation("table.field.duration_invalid".to_owned())
                });
            }
            // Colon format HH:MM:SS or MM:SS
            if s.contains(':') {
                let parts: Vec<&str> = s.split(':').collect();
                if parts.len() != 2 && parts.len() != 3 {
                    return Err(TableError::Validation(
                        "table.field.duration_invalid".to_owned(),
                    ));
                }
                let mut nums = Vec::with_capacity(parts.len());
                for p in parts {
                    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(TableError::Validation(
                            "table.field.duration_invalid".to_owned(),
                        ));
                    }
                    let v: i64 = p.parse().map_err(|_| {
                        TableError::Validation("table.field.duration_invalid".to_owned())
                    })?;
                    nums.push(v);
                }
                let (h, m, sec) = if nums.len() == 3 {
                    (nums[0], nums[1], nums[2])
                } else {
                    (0, nums[0], nums[1])
                };
                if m >= 60 || sec >= 60 {
                    return Err(TableError::Validation(
                        "table.field.duration_invalid".to_owned(),
                    ));
                }
                return h
                    .checked_mul(3600)
                    .and_then(|v| v.checked_add(m * 60))
                    .and_then(|v| v.checked_add(sec))
                    .ok_or_else(|| {
                        TableError::Validation("table.field.number_overflow".to_owned())
                    });
            }
            // Unit format e.g. 1h30m15s
            let mut total: i64 = 0;
            let mut cur_digits = String::new();
            let mut matched_any = false;
            for ch in s.chars() {
                if ch.is_ascii_digit() {
                    cur_digits.push(ch);
                } else if ch.is_ascii_whitespace() {
                    continue;
                } else {
                    if cur_digits.is_empty() {
                        return Err(TableError::Validation(
                            "table.field.duration_invalid".to_owned(),
                        ));
                    }
                    let n: i64 = cur_digits.parse().map_err(|_| {
                        TableError::Validation("table.field.duration_invalid".to_owned())
                    })?;
                    cur_digits.clear();
                    let mult = match ch.to_ascii_lowercase() {
                        'h' => 3600,
                        'm' => 60,
                        's' => 1,
                        _ => {
                            return Err(TableError::Validation(
                                "table.field.duration_invalid".to_owned(),
                            ));
                        }
                    };
                    total = total
                        .checked_add(n.checked_mul(mult).ok_or_else(|| {
                            TableError::Validation("table.field.number_overflow".to_owned())
                        })?)
                        .ok_or_else(|| {
                            TableError::Validation("table.field.number_overflow".to_owned())
                        })?;
                    matched_any = true;
                }
            }
            if !matched_any || !cur_digits.is_empty() {
                return Err(TableError::Validation(
                    "table.field.duration_invalid".to_owned(),
                ));
            }
            Ok(total)
        }
        _ => Err(TableError::Validation(
            "table.field.duration_invalid".to_owned(),
        )),
    }
}

pub fn format_duration_hms(secs: i64) -> String {
    let s = secs.max(0);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let rem = s % 60;
    format!("{h:02}:{m:02}:{rem:02}")
}

/// Rename an option while preserving its stable `opt_...` ID (0 records rewritten).
pub fn rename_select_option_in_tx(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
    option_id: &str,
    new_label: &str,
    new_color: Option<&str>,
    actor_uid: &str,
    now_ms: i64,
) -> Result<OptionMutationResult, TableError> {
    let label = new_label.trim();
    if label.is_empty() || label.chars().count() > 100 {
        return Err(TableError::Validation(
            "table.field.option_label_invalid".to_owned(),
        ));
    }
    let (field_id, field_type, cfg_str): (i64, String, String) = conn
        .query_row(
            "SELECT id, field_type, config_json FROM tbl_fields
             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, field_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| TableError::NotFound("table.field.not_found".to_owned()))?;

    if !matches!(
        field_type.as_str(),
        "status" | "single_select" | "multi_select"
    ) {
        return Err(TableError::Validation(
            "table.field.not_select_type".to_owned(),
        ));
    }
    let mut cfg: Value = serde_json::from_str(&cfg_str).unwrap_or_else(|_| json!({}));
    let mut options = extract_select_options(&cfg);
    let mut found = false;
    for opt in &mut options {
        if opt.id == option_id {
            opt.label = label.to_owned();
            if let Some(c) = new_color.map(str::trim).filter(|c| !c.is_empty()) {
                opt.color = c.to_owned();
            }
            found = true;
            break;
        }
    }
    if !found {
        return Err(TableError::NotFound(
            "table.field.option_not_found".to_owned(),
        ));
    }
    if !cfg.is_object() {
        cfg = json!({});
    }
    cfg.as_object_mut().unwrap().insert(
        "options".to_owned(),
        serde_json::to_value(&options).unwrap(),
    );
    let next_cfg = serde_json::to_string(&cfg).unwrap_or_else(|_| "{}".to_owned());

    conn.execute(
        "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![next_cfg, now_ms, field_id],
    )?;
    conn.execute(
        "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![actor_uid, now_ms, table_id],
    )?;
    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;
    Ok(OptionMutationResult {
        field_uid: field_uid.to_owned(),
        affected_record_count: 0,
        schema_version,
        options,
    })
}

/// Preview affected records BEFORE deleting or merging a select/status option.
pub fn preview_select_option_impact(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
    option_id: &str,
) -> Result<OptionImpactPreview, TableError> {
    let (field_type, cfg_str): (String, String) = conn
        .query_row(
            "SELECT field_type, config_json FROM tbl_fields
             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, field_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| TableError::NotFound("table.field.not_found".to_owned()))?;
    if !matches!(
        field_type.as_str(),
        "status" | "single_select" | "multi_select"
    ) {
        return Err(TableError::Validation(
            "table.field.not_select_type".to_owned(),
        ));
    }
    let cfg: Value = serde_json::from_str(&cfg_str).unwrap_or_else(|_| json!({}));
    let options = extract_select_options(&cfg);
    let opt = options
        .iter()
        .find(|o| o.id == option_id)
        .ok_or_else(|| TableError::NotFound("table.field.option_not_found".to_owned()))?;

    let mut stmt = conn.prepare(
        "SELECT record_uid, values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL ORDER BY id ASC",
    )?;
    let mut count = 0i64;
    let mut samples = Vec::new();
    let rows = stmt.query_map([table_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (ruid, raw) = row?;
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
            && let Some(val) = map.get(field_uid)
            && value_references_option(val, &field_type, option_id)
        {
            count += 1;
            if samples.len() < 10 {
                samples.push(ruid);
            }
        }
    }
    Ok(OptionImpactPreview {
        field_uid: field_uid.to_owned(),
        option_id: option_id.to_owned(),
        option_label: opt.label.clone(),
        affected_record_count: count,
        sample_record_uids: samples,
    })
}

fn value_references_option(val: &Value, field_type: &str, option_id: &str) -> bool {
    match field_type {
        "status" | "single_select" => val.as_str() == Some(option_id),
        "multi_select" => val
            .as_array()
            .is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some(option_id))),
        _ => false,
    }
}

/// Delete or merge an option (`merge_into_option_id: Some(target)` merges; `None` removes and clears).
#[allow(clippy::too_many_arguments)]
pub fn delete_or_merge_select_option_in_tx(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
    source_option_id: &str,
    merge_into_option_id: Option<&str>,
    actor_uid: &str,
    now_ms: i64,
) -> Result<OptionMutationResult, TableError> {
    if let Some(target_id) = merge_into_option_id
        && target_id == source_option_id
    {
        return Err(TableError::Validation(
            "table.field.option_merge_same".to_owned(),
        ));
    }
    let (field_id, field_type, cfg_str): (i64, String, String) = conn
        .query_row(
            "SELECT id, field_type, config_json FROM tbl_fields
             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, field_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| TableError::NotFound("table.field.not_found".to_owned()))?;
    if !matches!(
        field_type.as_str(),
        "status" | "single_select" | "multi_select"
    ) {
        return Err(TableError::Validation(
            "table.field.not_select_type".to_owned(),
        ));
    }
    let mut cfg: Value = serde_json::from_str(&cfg_str).unwrap_or_else(|_| json!({}));
    let mut options = extract_select_options(&cfg);
    if !options.iter().any(|o| o.id == source_option_id) {
        return Err(TableError::NotFound(
            "table.field.option_not_found".to_owned(),
        ));
    }
    if let Some(target_id) = merge_into_option_id
        && !options.iter().any(|o| o.id == target_id)
    {
        return Err(TableError::NotFound(
            "table.field.option_target_not_found".to_owned(),
        ));
    }

    let mut stmt = conn.prepare(
        "SELECT id, values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let records: Vec<(i64, String)> = stmt
        .query_map([table_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut affected = 0i64;
    for (rec_id, raw) in records {
        let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(cur_val) = map.get(field_uid).cloned() else {
            continue;
        };
        if !value_references_option(&cur_val, &field_type, source_option_id) {
            continue;
        }
        match field_type.as_str() {
            "status" | "single_select" => {
                if let Some(target_id) = merge_into_option_id {
                    map.insert(field_uid.to_owned(), Value::String(target_id.to_owned()));
                } else {
                    map.remove(field_uid);
                }
            }
            "multi_select" => {
                let mut next_arr: Vec<Value> = Vec::new();
                let mut seen = HashSet::new();
                if let Some(arr) = cur_val.as_array() {
                    for item in arr {
                        let Some(id) = item.as_str() else { continue };
                        let mapped = if id == source_option_id {
                            merge_into_option_id
                        } else {
                            Some(id)
                        };
                        if let Some(keep) = mapped
                            && seen.insert(keep.to_owned())
                        {
                            next_arr.push(Value::String(keep.to_owned()));
                        }
                    }
                }
                if next_arr.is_empty() {
                    map.remove(field_uid);
                } else {
                    map.insert(field_uid.to_owned(), Value::Array(next_arr));
                }
            }
            _ => {}
        }
        let next_json =
            serde_json::to_string(&Value::Object(map)).unwrap_or_else(|_| "{}".to_owned());
        conn.execute(
            "UPDATE tbl_records SET values_json = ?1, version = version + 1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
            params![next_json, actor_uid, now_ms, rec_id],
        )?;
        affected += 1;
    }

    options.retain(|o| o.id != source_option_id);
    if !cfg.is_object() {
        cfg = json!({});
    }
    cfg.as_object_mut().unwrap().insert(
        "options".to_owned(),
        serde_json::to_value(&options).unwrap(),
    );
    let next_cfg = serde_json::to_string(&cfg).unwrap_or_else(|_| "{}".to_owned());

    conn.execute(
        "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![next_cfg, now_ms, field_id],
    )?;
    conn.execute(
        "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![actor_uid, now_ms, table_id],
    )?;
    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;
    Ok(OptionMutationResult {
        field_uid: field_uid.to_owned(),
        affected_record_count: affected,
        schema_version,
        options,
    })
}

// ============================================================================
// T063: Authorized Resource References, Zero-Leak Stale Redaction & System Fields
// ============================================================================

/// Returns true for fields whose values are owned by the system and NEVER user-writable.
pub fn is_system_readonly_field(field_type: &str) -> bool {
    matches!(
        field_type,
        "auto_number"
            | "created_at"
            | "created_by"
            | "updated_at"
            | "updated_by"
            | "lookup"
            | "rollup"
            | "formula"
    )
}

pub fn is_reference_field(field_type: &str) -> bool {
    matches!(
        field_type,
        "member" | "agent" | "task" | "document" | "attachment"
    )
}

/// Validate that a referenced resource UID exists, is active, and is authorized within `project_id`.
pub fn validate_authorized_reference(
    conn: &Connection,
    project_id: i64,
    field_type: &str,
    ref_uid: &str,
) -> Result<(), TableError> {
    let uid = ref_uid.trim();
    if uid.is_empty() {
        return Err(TableError::Validation(
            "table.field.reference_invalid".to_owned(),
        ));
    }
    let authorized: bool = match field_type {
        "member" => {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM users u
                 WHERE u.user_uid = ?1 AND u.status = 'active'
                   AND (
                       EXISTS (
                           SELECT 1 FROM project_memberships pm
                           WHERE pm.project_id = ?2 AND pm.subject_uid = u.user_uid AND pm.subject_kind = 'human'
                       )
                       OR EXISTS (
                           SELECT 1 FROM team_memberships tm
                           WHERE tm.user_id = u.id AND tm.role IN ('root_admin', 'team_owner', 'team_admin')
                       )
                   )",
                params![uid, project_id],
                |r| r.get(0),
            )?;
            cnt > 0
        }
        "agent" => {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM agents a
                 WHERE a.agent_uid = ?1 AND a.status = 'active'
                   AND EXISTS (
                       SELECT 1 FROM project_memberships pm
                       WHERE pm.project_id = ?2 AND pm.subject_uid = a.agent_uid
                   )",
                params![uid, project_id],
                |r| r.get(0),
            )?;
            cnt > 0
        }
        "task" => {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tasks
                 WHERE task_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![uid, project_id],
                |r| r.get(0),
            )?;
            cnt > 0
        }
        "document" => {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM doc_documents
                 WHERE doc_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![uid, project_id],
                |r| r.get(0),
            )?;
            cnt > 0
        }
        "attachment" => {
            let cnt: i64 = conn.query_row(
                "SELECT COUNT(1) FROM files
                 WHERE file_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![uid, project_id],
                |r| r.get(0),
            )?;
            cnt > 0
        }
        _ => {
            return Err(TableError::Validation(
                "table.field.invalid_type".to_owned(),
            ));
        }
    };

    if authorized {
        Ok(())
    } else {
        Err(TableError::Validation(format!(
            "table.field.reference_unauthorized:{field_type}"
        )))
    }
}

/// Resolve a stored reference UID for read display.
///
/// SECURITY INVARIANT (PRD §7.2, T063):
/// If the target resource has been deleted, revoked, disabled, or moved outside the project,
/// returns strictly `{ "ref_uid": uid, "stale": true }` with ZERO title/name/email/filename leak.
pub fn resolve_reference_for_read(
    conn: &Connection,
    project_id: i64,
    field_type: &str,
    ref_uid: &str,
) -> Result<Value, TableError> {
    let label: Option<String> = match field_type {
        "member" => conn
            .query_row(
                "SELECT u.username_raw FROM users u
                 WHERE u.user_uid = ?1 AND u.status = 'active'
                   AND (
                       EXISTS (
                           SELECT 1 FROM project_memberships pm
                           WHERE pm.project_id = ?2 AND pm.subject_uid = u.user_uid AND pm.subject_kind = 'human'
                       )
                       OR EXISTS (
                           SELECT 1 FROM team_memberships tm
                           WHERE tm.user_id = u.id AND tm.role IN ('root_admin', 'team_owner', 'team_admin')
                       )
                   )",
                params![ref_uid, project_id],
                |r| r.get(0),
            )
            .optional()?,
        "agent" => conn
            .query_row(
                "SELECT a.display_name FROM agents a
                 WHERE a.agent_uid = ?1 AND a.status = 'active'
                   AND EXISTS (
                       SELECT 1 FROM project_memberships pm
                       WHERE pm.project_id = ?2 AND pm.subject_uid = a.agent_uid
                   )",
                params![ref_uid, project_id],
                |r| r.get(0),
            )
            .optional()?,
        "task" => conn
            .query_row(
                "SELECT title FROM tasks
                 WHERE task_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![ref_uid, project_id],
                |r| r.get(0),
            )
            .optional()?,
        "document" => conn
            .query_row(
                "SELECT title FROM doc_documents
                 WHERE doc_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![ref_uid, project_id],
                |r| r.get(0),
            )
            .optional()?,
        "attachment" => conn
            .query_row(
                "SELECT name FROM files
                 WHERE file_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                params![ref_uid, project_id],
                |r| r.get(0),
            )
            .optional()?,
        _ => None,
    };

    match label {
        Some(lbl) => Ok(json!({
            "ref_uid": ref_uid,
            "kind": field_type,
            "label": lbl,
            "stale": false
        })),
        None => Ok(json!({
            "ref_uid": ref_uid,
            "stale": true
        })),
    }
}

/// Atomically allocate the next monotonic auto-number sequence from `tbl_tables.auto_number_seq`.
pub fn allocate_auto_number_in_tx(
    conn: &Connection,
    table_id: i64,
    field_config: &Value,
) -> Result<Value, TableError> {
    let seq: i64 = conn.query_row(
        "UPDATE tbl_tables SET auto_number_seq = auto_number_seq + 1
         WHERE id = ?1
         RETURNING auto_number_seq",
        [table_id],
        |r| r.get(0),
    )?;
    let prefix = field_config
        .get("prefix")
        .and_then(Value::as_str)
        .unwrap_or("");
    let pad_width = field_config
        .get("pad_width")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    if prefix.is_empty() && pad_width == 0 {
        Ok(Value::Number(seq.into()))
    } else {
        Ok(Value::String(format!(
            "{prefix}{seq:0width$}",
            width = pad_width
        )))
    }
}

/// Synthesize read-only system fields (`created_at`, `created_by`, `updated_at`, `updated_by`)
/// and resolve authorized/stale references when projecting a record for reading.
#[allow(clippy::too_many_arguments)]
pub fn hydrate_record_values_for_read(
    conn: &Connection,
    project_id: i64,
    fields: &[FieldDef],
    values: &mut Map<String, Value>,
    created_by_uid: &str,
    updated_by_uid: &str,
    created_at_ms: i64,
    updated_at_ms: i64,
) -> Result<(), TableError> {
    for f in fields {
        match f.field_type.as_str() {
            "created_at" => {
                values.insert(
                    f.field_uid.clone(),
                    Value::String(format_ms_rfc3339(created_at_ms)),
                );
            }
            "created_by" => {
                values.insert(
                    f.field_uid.clone(),
                    Value::String(created_by_uid.to_owned()),
                );
            }
            "updated_at" => {
                values.insert(
                    f.field_uid.clone(),
                    Value::String(format_ms_rfc3339(updated_at_ms)),
                );
            }
            "updated_by" => {
                values.insert(
                    f.field_uid.clone(),
                    Value::String(updated_by_uid.to_owned()),
                );
            }
            ft if is_reference_field(ft) => {
                if let Some(raw) = values.get(&f.field_uid).cloned() {
                    let resolved = match raw {
                        Value::String(uid) => {
                            resolve_reference_for_read(conn, project_id, ft, &uid)?
                        }
                        Value::Array(arr) => {
                            let mut out = Vec::with_capacity(arr.len());
                            for item in arr {
                                if let Some(uid) = item.as_str() {
                                    out.push(resolve_reference_for_read(
                                        conn, project_id, ft, uid,
                                    )?);
                                }
                            }
                            Value::Array(out)
                        }
                        other => other,
                    };
                    values.insert(f.field_uid.clone(), resolved);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn format_ms_rfc3339(ms: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|dt| dt.format(&Rfc3339).ok())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned())
}

// ============================================================================
// Unified Cell Validation & Canonicalization (T061 + T062 + T063)
// ============================================================================

fn config_u32(cfg: &Value, key: &str, default: u32) -> u32 {
    cfg.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(default)
}

fn check_decimal_bounds(
    dec: FixedDecimal,
    cfg: &Value,
    err_prefix: &str,
) -> Result<(), TableError> {
    let allow_neg = cfg
        .get("allow_negative")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !allow_neg && dec.is_negative() {
        return Err(TableError::Validation(format!(
            "{err_prefix}.negative_not_allowed"
        )));
    }
    if let Some(min_v) = cfg.get("min")
        && !min_v.is_null()
    {
        let min_d = FixedDecimal::from_json_value(min_v)?;
        if dec.checked_cmp(min_d)? == std::cmp::Ordering::Less {
            return Err(TableError::Validation(format!("{err_prefix}.below_min")));
        }
    }
    if let Some(max_v) = cfg.get("max")
        && !max_v.is_null()
    {
        let max_d = FixedDecimal::from_json_value(max_v)?;
        if dec.checked_cmp(max_d)? == std::cmp::Ordering::Greater {
            return Err(TableError::Validation(format!("{err_prefix}.above_max")));
        }
    }
    Ok(())
}

fn validate_url(raw: &str) -> Result<String, TableError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 2048 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(TableError::Validation("table.field.url_invalid".to_owned()));
    }
    let lower = s.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https://", &s[8..])
    } else if lower.starts_with("http://") {
        ("http://", &s[7..])
    } else {
        return Err(TableError::Validation(
            "table.field.url_scheme_invalid".to_owned(),
        ));
    };
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err(TableError::Validation("table.field.url_invalid".to_owned()));
    }
    Ok(format!("{scheme}{rest}"))
}

fn validate_email(raw: &str) -> Result<String, TableError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 320 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(TableError::Validation(
            "table.field.email_invalid".to_owned(),
        ));
    }
    let mut parts = s.split('@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    if parts.next().is_some()
        || local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || domain.len() < 3
        || domain.len() > 255
        || !domain.contains('.')
    {
        return Err(TableError::Validation(
            "table.field.email_invalid".to_owned(),
        ));
    }
    for label in domain.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(TableError::Validation(
                "table.field.email_invalid".to_owned(),
            ));
        }
    }
    Ok(format!("{local}@{}", domain.to_ascii_lowercase()))
}

fn validate_phone(raw: &str) -> Result<String, TableError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 40 {
        return Err(TableError::Validation(
            "table.field.phone_invalid".to_owned(),
        ));
    }
    let mut digits = 0usize;
    for (idx, ch) in s.chars().enumerate() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if ch == '+' {
            if idx != 0 {
                return Err(TableError::Validation(
                    "table.field.phone_invalid".to_owned(),
                ));
            }
        } else if !matches!(ch, ' ' | '-' | '(' | ')' | '.') {
            return Err(TableError::Validation(
                "table.field.phone_invalid".to_owned(),
            ));
        }
    }
    if !(5..=20).contains(&digits) {
        return Err(TableError::Validation(
            "table.field.phone_invalid".to_owned(),
        ));
    }
    // Preserve raw formatted string including leading zeros and country prefix
    Ok(s.to_owned())
}

fn extract_ref_uid(val: &Value) -> Result<String, TableError> {
    match val {
        Value::String(s) if !s.trim().is_empty() => Ok(s.trim().to_owned()),
        Value::Object(obj) => obj
            .get("ref_uid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| TableError::Validation("table.field.reference_invalid".to_owned())),
        _ => Err(TableError::Validation(
            "table.field.reference_invalid".to_owned(),
        )),
    }
}

/// Validate and canonicalize a single user-supplied cell value for a field.
/// Returns `Ok(None)` when the value represents empty/null (caller enforces `is_required`).
/// Pass `conn_and_project: Some((conn, project_id))` to validate authorized resource references (T063).
pub fn validate_and_canonicalize_value(
    field: &FieldDef,
    raw: &Value,
    conn_and_project: Option<(&Connection, i64)>,
) -> Result<Option<Value>, TableError> {
    if raw.is_null() {
        return Ok(None);
    }

    match field.field_type.as_str() {
        "text" => {
            let s = match raw {
                Value::String(s) => s.clone(),
                Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => {
                    return Err(TableError::Validation(
                        "table.field.text_invalid".to_owned(),
                    ));
                }
            };
            if s.is_empty() {
                return Ok(None);
            }
            let multiline = field
                .config
                .get("multiline")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !multiline && (s.contains('\n') || s.contains('\r')) {
                return Err(TableError::Validation(
                    "table.field.text_single_line_only".to_owned(),
                ));
            }
            let max_len = field
                .config
                .get("max_length")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(MAX_TEXT_CHARS)
                .min(MAX_TEXT_CHARS);
            if s.chars().count() > max_len {
                return Err(TableError::Validation(
                    "table.field.text_too_long".to_owned(),
                ));
            }
            // Exact preservation: keeps leading zeros & long numeric IDs intact
            Ok(Some(Value::String(s)))
        }
        "url" => {
            let s = raw
                .as_str()
                .ok_or_else(|| TableError::Validation("table.field.url_invalid".to_owned()))?;
            if s.trim().is_empty() {
                return Ok(None);
            }
            Ok(Some(Value::String(validate_url(s)?)))
        }
        "email" => {
            let s = raw
                .as_str()
                .ok_or_else(|| TableError::Validation("table.field.email_invalid".to_owned()))?;
            if s.trim().is_empty() {
                return Ok(None);
            }
            Ok(Some(Value::String(validate_email(s)?)))
        }
        "phone" => {
            let s = raw
                .as_str()
                .ok_or_else(|| TableError::Validation("table.field.phone_invalid".to_owned()))?;
            if s.trim().is_empty() {
                return Ok(None);
            }
            Ok(Some(Value::String(validate_phone(s)?)))
        }
        "integer" => {
            let n: i64 = match raw {
                Value::Number(num) => num.as_i64().ok_or_else(|| {
                    TableError::Validation("table.field.integer_invalid".to_owned())
                })?,
                Value::String(s) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        return Ok(None);
                    }
                    trimmed.parse::<i64>().map_err(|_| {
                        TableError::Validation("table.field.integer_invalid".to_owned())
                    })?
                }
                _ => {
                    return Err(TableError::Validation(
                        "table.field.integer_invalid".to_owned(),
                    ));
                }
            };
            let allow_neg = field
                .config
                .get("allow_negative")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if !allow_neg && n < 0 {
                return Err(TableError::Validation(
                    "table.field.integer_negative_not_allowed".to_owned(),
                ));
            }
            if let Some(min_v) = field.config.get("min").and_then(Value::as_i64)
                && n < min_v
            {
                return Err(TableError::Validation(
                    "table.field.integer_below_min".to_owned(),
                ));
            }
            if let Some(max_v) = field.config.get("max").and_then(Value::as_i64)
                && n > max_v
            {
                return Err(TableError::Validation(
                    "table.field.integer_above_max".to_owned(),
                ));
            }
            Ok(Some(Value::Number(n.into())))
        }
        "decimal" => {
            if let Value::String(s) = raw
                && s.trim().is_empty()
            {
                return Ok(None);
            }
            let scale = config_u32(&field.config, "scale", 2).min(MAX_DECIMAL_SCALE);
            let rounding = RoundingMode::from_config(&field.config);
            let dec = FixedDecimal::from_json_value(raw)?.rescale(scale, rounding)?;
            check_decimal_bounds(dec, &field.config, "table.decimal")?;
            Ok(Some(Value::String(dec.to_canonical_string())))
        }
        "currency" => {
            if let Value::String(s) = raw
                && s.trim().is_empty()
            {
                return Ok(None);
            }
            let ccy_val = parse_currency_cell(raw, &field.config)?;
            Ok(Some(json!({
                "amount": ccy_val.amount,
                "currency": ccy_val.currency
            })))
        }
        "percent" => {
            let cleaned: Value = match raw {
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        return Ok(None);
                    }
                    let stripped = t.strip_suffix('%').unwrap_or(t).trim();
                    Value::String(stripped.to_owned())
                }
                other => other.clone(),
            };
            let scale = config_u32(&field.config, "scale", 2).min(MAX_PERCENT_SCALE);
            let rounding = RoundingMode::from_config(&field.config);
            let dec = FixedDecimal::from_json_value(&cleaned)?.rescale(scale, rounding)?;
            check_decimal_bounds(dec, &field.config, "table.percent")?;
            Ok(Some(Value::String(dec.to_canonical_string())))
        }
        "date" => {
            let s = raw
                .as_str()
                .ok_or_else(|| TableError::Validation("table.field.date_invalid".to_owned()))?;
            if s.trim().is_empty() {
                return Ok(None);
            }
            Ok(Some(Value::String(validate_pure_date(s)?)))
        }
        "datetime" => {
            let s = raw
                .as_str()
                .ok_or_else(|| TableError::Validation("table.field.datetime_invalid".to_owned()))?;
            if s.trim().is_empty() {
                return Ok(None);
            }
            let (norm, _) = validate_datetime_rfc3339(s)?;
            Ok(Some(Value::String(norm)))
        }
        "duration" => {
            if let Value::String(s) = raw
                && s.trim().is_empty()
            {
                return Ok(None);
            }
            let secs = parse_duration_seconds(raw)?;
            Ok(Some(Value::Number(secs.into())))
        }
        "status" | "single_select" => {
            let s = raw
                .as_str()
                .ok_or_else(|| TableError::Validation("table.field.option_invalid".to_owned()))?
                .trim();
            if s.is_empty() {
                return Ok(None);
            }
            let options = extract_select_options(&field.config);
            if options.iter().any(|o| o.id == s) {
                Ok(Some(Value::String(s.to_owned())))
            } else {
                Err(TableError::Validation(
                    "table.field.option_not_found".to_owned(),
                ))
            }
        }
        "multi_select" => {
            let arr = raw.as_array().ok_or_else(|| {
                TableError::Validation("table.field.multi_select_invalid".to_owned())
            })?;
            if arr.is_empty() {
                return Ok(None);
            }
            let options = extract_select_options(&field.config);
            let valid_ids: HashSet<&str> = options.iter().map(|o| o.id.as_str()).collect();
            let mut seen = HashSet::new();
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let id = item
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        TableError::Validation("table.field.option_invalid".to_owned())
                    })?;
                if !valid_ids.contains(id) {
                    return Err(TableError::Validation(
                        "table.field.option_not_found".to_owned(),
                    ));
                }
                if seen.insert(id.to_owned()) {
                    out.push(Value::String(id.to_owned()));
                }
            }
            Ok(Some(Value::Array(out)))
        }
        "checkbox" => match raw {
            Value::Bool(b) => Ok(Some(Value::Bool(*b))),
            _ => Err(TableError::Validation(
                "table.field.checkbox_invalid".to_owned(),
            )),
        },
        ft if is_reference_field(ft) => {
            let allow_multiple = field
                .config
                .get("allow_multiple")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if allow_multiple {
                let arr = match raw {
                    Value::Array(a) => a.clone(),
                    single => vec![single.clone()],
                };
                if arr.is_empty() {
                    return Ok(None);
                }
                let mut seen = HashSet::new();
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    let uid = extract_ref_uid(&item)?;
                    if let Some((conn, proj_id)) = conn_and_project {
                        validate_authorized_reference(conn, proj_id, ft, &uid)?;
                    }
                    if seen.insert(uid.clone()) {
                        out.push(Value::String(uid));
                    }
                }
                Ok(Some(Value::Array(out)))
            } else {
                if let Value::String(s) = raw
                    && s.trim().is_empty()
                {
                    return Ok(None);
                }
                let uid = extract_ref_uid(raw)?;
                if let Some((conn, proj_id)) = conn_and_project {
                    validate_authorized_reference(conn, proj_id, ft, &uid)?;
                }
                Ok(Some(Value::String(uid)))
            }
        }
        ft if is_system_readonly_field(ft) => Err(TableError::Validation(format!(
            "table.field.system_readonly:{}",
            field.field_uid
        ))),
        _ => Ok(Some(raw.clone())),
    }
}

/// Validate a complete record payload (create or merged update):
/// 1. Rejects any unknown/out-of-range `field_uid` and any manual write attempt on system read-only fields
///    (`auto_number`, `created_*`, `updated_*`, `lookup`, `rollup`, `formula`).
/// 2. Merges incoming patch values into `existing` (preserving untouched fields; explicit `null`/empty clears).
/// 3. On create: applies field `default_value` when absent and allocates `auto_number` sequences.
/// 4. Validates & canonicalizes all provided fields (including authorized references).
/// 5. Enforces `is_required` on every active non-system field.
#[allow(clippy::too_many_arguments)]
pub fn prepare_record_values_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    fields: &[FieldDef],
    existing: Option<&Map<String, Value>>,
    incoming: Map<String, Value>,
    is_create: bool,
) -> Result<Map<String, Value>, TableError> {
    let field_by_uid: HashMap<&str, &FieldDef> =
        fields.iter().map(|f| (f.field_uid.as_str(), f)).collect();

    // 1. Explicitly reject unknown field UIDs and manual writes to system read-only fields (T063/T066)
    for k in incoming.keys() {
        let Some(f) = field_by_uid.get(k.as_str()) else {
            return Err(TableError::Validation(format!("table.field.unknown:{k}")));
        };
        if is_system_readonly_field(&f.field_type) {
            return Err(TableError::Validation(format!(
                "table.field.system_readonly:{}",
                f.field_uid
            )));
        }
    }

    let mut out = existing.cloned().unwrap_or_default();

    // 2. Apply incoming patch values with strict type validation & canonicalization
    for (k, v) in incoming {
        let Some(f) = field_by_uid.get(k.as_str()) else {
            return Err(TableError::Validation(format!("table.field.unknown:{k}")));
        };
        match validate_and_canonicalize_value(f, &v, Some((conn, project_id)))? {
            Some(canon) => {
                out.insert(k, canon);
            }
            None => {
                out.remove(&k);
            }
        }
    }

    // 3. On create: populate default values and allocate auto_number sequences
    if is_create {
        for f in fields {
            if f.field_type == "auto_number" {
                let seq_val = allocate_auto_number_in_tx(conn, table_id, &f.config)?;
                out.insert(f.field_uid.clone(), seq_val);
            } else if !is_system_readonly_field(&f.field_type)
                && !out.contains_key(&f.field_uid)
                && let Some(ref def_val) = f.default_value
                && let Some(canon) =
                    validate_and_canonicalize_value(f, def_val, Some((conn, project_id)))?
            {
                out.insert(f.field_uid.clone(), canon);
            }
        }
    }

    // 4. Enforce is_required on all active non-system fields (T064)
    for f in fields {
        if f.is_required && !is_system_readonly_field(&f.field_type) {
            let missing = match out.get(&f.field_uid) {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s.is_empty(),
                Some(Value::Array(a)) => a.is_empty(),
                _ => false,
            };
            if missing {
                return Err(TableError::Validation(format!(
                    "table.field.required:{}",
                    f.field_uid
                )));
            }
        }
    }

    Ok(out)
}

// ============================================================================
// T064: Typed Index Parts + Atomic Uniqueness Key
// ============================================================================

/// Compute `(text_val, num_val, int_val, unique_key)` for `tbl_typed_indexes`.
/// `unique_key` is populated ONLY when `field.is_unique == true` and value is non-null,
/// so SQLite's partial unique index `idx_tbl_typed_unique` atomically enforces uniqueness!
pub fn extract_typed_index_and_unique_key(
    field: &FieldDef,
    val: &Value,
) -> (Option<String>, Option<f64>, Option<i64>, Option<String>) {
    if val.is_null() {
        return (None, None, None, None);
    }
    let (text_v, num_v, int_v, canon_key) = match field.field_type.as_str() {
        "currency" => {
            let amt = val.get("amount").and_then(Value::as_str).unwrap_or("");
            let ccy = val.get("currency").and_then(Value::as_str).unwrap_or("");
            let key = format!("{ccy}:{amt}");
            let num = amt.parse::<f64>().ok();
            (Some(key.clone()), num, None, Some(key))
        }
        "decimal" | "percent" => {
            let s = val
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| val.to_string());
            let num = s.parse::<f64>().ok();
            (Some(s.clone()), num, None, Some(s))
        }
        "integer" | "duration" => {
            let i = val.as_i64();
            let s = i.map(|v| v.to_string());
            (s.clone(), i.map(|v| v as f64), i, s)
        }
        "datetime" => {
            let s = val.as_str().unwrap_or("").to_owned();
            let ts = validate_datetime_rfc3339(&s).ok().map(|(_, ms)| ms);
            (
                Some(s.clone()),
                ts.map(|v| v as f64),
                ts,
                ts.map(|v| v.to_string()).or(Some(s)),
            )
        }
        "checkbox" => {
            let b = val.as_bool().unwrap_or(false);
            let s = if b { "true" } else { "false" }.to_owned();
            (Some(s.clone()), None, Some(i64::from(b)), Some(s))
        }
        _ => match val {
            Value::String(s) if !s.is_empty() => {
                let int_v = s.parse::<i64>().ok();
                let num_v = s.parse::<f64>().ok();
                (Some(s.clone()), num_v, int_v, Some(s.clone()))
            }
            Value::Number(n) => {
                let s = n.to_string();
                (Some(s.clone()), n.as_f64(), n.as_i64(), Some(s))
            }
            other => {
                let s = other.to_string();
                (Some(s.clone()), None, None, Some(s))
            }
        },
    };
    let unique_key = if field.is_unique { canon_key } else { None };
    (text_v, num_v, int_v, unique_key)
}

/// Sync `tbl_typed_indexes` (including atomic `unique_key`) for one record inside a write tx.
/// Maps `SQLITE_CONSTRAINT_UNIQUE` to `TableError::Conflict("table.field.unique_violation:<field_uid>")`.
pub fn sync_record_typed_indexes_v2(
    conn: &Connection,
    table_id: i64,
    record_id: i64,
    fields: &[FieldDef],
    field_ids: &HashMap<String, i64>,
    values: &Map<String, Value>,
) -> Result<(), TableError> {
    conn.execute(
        "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND record_id = ?2",
        params![table_id, record_id],
    )?;
    for f in fields {
        if !(f.is_indexed || f.is_unique) {
            continue;
        }
        let Some(&field_id) = field_ids.get(&f.field_uid) else {
            continue;
        };
        let Some(val) = values.get(&f.field_uid) else {
            continue;
        };
        let (text_v, num_v, int_v, unique_key) = extract_typed_index_and_unique_key(f, val);
        if text_v.is_none() && num_v.is_none() && int_v.is_none() && unique_key.is_none() {
            continue;
        }
        let res = conn.execute(
            "INSERT INTO tbl_typed_indexes
             (table_id, field_id, record_id, text_val, num_val, int_val, unique_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                table_id, field_id, record_id, text_v, num_v, int_v, unique_key
            ],
        );
        if let Err(err) = res {
            if is_sqlite_unique_violation(&err) {
                return Err(TableError::Conflict(format!(
                    "table.field.unique_violation:{}",
                    f.field_uid
                )));
            }
            return Err(TableError::Sql(err));
        }
    }
    Ok(())
}

/// Rebuild `tbl_typed_indexes` for a single field (used when toggling `is_indexed` / `is_unique`
/// or after type conversion / option merge). Fails atomically with `TableError::Conflict` if
/// `field.is_unique` is enabled while duplicate non-null values already exist.
pub fn rebuild_field_typed_index_v2(
    conn: &Connection,
    table_id: i64,
    field_id: i64,
    field: &FieldDef,
) -> Result<(), TableError> {
    conn.execute(
        "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND field_id = ?2",
        params![table_id, field_id],
    )?;
    if !(field.is_indexed || field.is_unique) {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "SELECT id, values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let rows: Vec<(i64, String)> = stmt
        .query_map([table_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    for (record_id, values_json) in rows {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&values_json)
            && let Some(val) = map.get(&field.field_uid)
        {
            let (text_v, num_v, int_v, unique_key) = extract_typed_index_and_unique_key(field, val);
            if text_v.is_none() && num_v.is_none() && int_v.is_none() && unique_key.is_none() {
                continue;
            }
            let res = conn.execute(
                "INSERT INTO tbl_typed_indexes
                 (table_id, field_id, record_id, text_val, num_val, int_val, unique_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    table_id, field_id, record_id, text_v, num_v, int_v, unique_key
                ],
            );
            if let Err(err) = res {
                if is_sqlite_unique_violation(&err) {
                    return Err(TableError::Conflict(format!(
                        "table.field.unique_violation_existing:{}",
                        field.field_uid
                    )));
                }
                return Err(TableError::Sql(err));
            }
        }
    }
    Ok(())
}

pub fn is_sqlite_unique_violation(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(e, _) if e.code == ErrorCode::ConstraintViolation
    )
}

// ============================================================================
// T064: Primary Field Switching
// ============================================================================

pub fn is_primary_eligible_field_type(field_type: &str) -> bool {
    matches!(
        field_type,
        "text"
            | "url"
            | "email"
            | "phone"
            | "integer"
            | "decimal"
            | "currency"
            | "percent"
            | "date"
            | "datetime"
            | "status"
            | "single_select"
            | "auto_number"
    )
}

pub fn set_primary_field_in_tx(
    conn: &Connection,
    table_id: i64,
    target_field_uid: &str,
    actor_uid: &str,
    now_ms: i64,
) -> Result<i64, TableError> {
    let target_type: Option<String> = conn
        .query_row(
            "SELECT field_type FROM tbl_fields
             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, target_field_uid],
            |r| r.get(0),
        )
        .optional()?;
    let Some(ft) = target_type else {
        return Err(TableError::NotFound("table.field.not_found".to_owned()));
    };
    if !is_primary_eligible_field_type(&ft) {
        return Err(TableError::Validation(
            "table.field.primary_ineligible".to_owned(),
        ));
    }

    conn.execute(
        "UPDATE tbl_fields SET is_primary = 0, updated_at_ms = ?1 WHERE table_id = ?2 AND is_primary = 1",
        params![now_ms, table_id],
    )?;
    conn.execute(
        "UPDATE tbl_fields SET is_primary = 1, updated_at_ms = ?1 WHERE table_id = ?2 AND field_uid = ?3",
        params![now_ms, table_id, target_field_uid],
    )?;
    conn.execute(
        "UPDATE tbl_tables
         SET primary_field_uid = ?1, schema_version = schema_version + 1,
             updated_by_uid = ?2, updated_at_ms = ?3
         WHERE id = ?4",
        params![target_field_uid, actor_uid, now_ms, table_id],
    )?;
    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;
    Ok(schema_version)
}

// ============================================================================
// T064: Type Conversion Preview & Commit (preserves old value on failure!)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionCellStatus {
    Ok,
    Lossy,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionSample {
    pub record_uid: String,
    pub old_value: Value,
    pub new_value: Option<Value>,
    pub status: ConversionCellStatus,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeConversionPreview {
    pub field_uid: String,
    pub from_type: String,
    pub to_type: String,
    pub total_records: usize,
    pub non_empty_count: usize,
    pub success_count: usize,
    pub lossy_count: usize,
    pub failed_count: usize,
    pub samples: Vec<ConversionSample>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConversionFailureMode {
    /// Reject conversion and keep old field type + old values if ANY record fails conversion.
    #[default]
    #[serde(alias = "abort")]
    AbortOnFailure,
    /// Convert convertible cells and preserve original old value untouched on failed records (never silently clear).
    #[serde(alias = "keep_old")]
    PreserveFailedCells,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeConversionCommitResult {
    pub field_uid: String,
    pub from_type: String,
    pub to_type: String,
    pub schema_version: i64,
    pub converted_count: usize,
    pub lossy_count: usize,
    pub preserved_failed_count: usize,
    pub preserved_record_uids: Vec<String>,
}

/// Pure cell conversion evaluator returning `(new_value, status, optional_reason)`.
pub fn convert_cell_value(
    val: &Value,
    from_type: &str,
    to_field: &FieldDef,
) -> (Option<Value>, ConversionCellStatus, Option<String>) {
    if val.is_null() {
        return (None, ConversionCellStatus::Ok, None);
    }

    // Direct target-specific conversions where lossiness must be explicitly detected
    match (from_type, to_field.field_type.as_str()) {
        // Any -> text
        (_, "text") => {
            let text_str = match val {
                Value::String(s) => s.clone(),
                Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
                Value::Number(n) => n.to_string(),
                Value::Object(o) if from_type == "currency" => {
                    let amt = o.get("amount").and_then(Value::as_str).unwrap_or("");
                    let ccy = o.get("currency").and_then(Value::as_str).unwrap_or("");
                    format!("{ccy} {amt}").trim().to_owned()
                }
                other => other.to_string(),
            };
            let multiline = to_field
                .config
                .get("multiline")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !multiline && (text_str.contains('\n') || text_str.contains('\r')) {
                let flattened = text_str.replace("\r\n", " ").replace(['\n', '\r'], " ");
                return (
                    Some(Value::String(flattened)),
                    ConversionCellStatus::Lossy,
                    Some("newlines_flattened".to_owned()),
                );
            }
            return (
                Some(Value::String(text_str)),
                ConversionCellStatus::Ok,
                None,
            );
        }
        // decimal / percent -> integer (lossy if fractional digits != 0)
        ("decimal" | "percent" | "text", "integer") => {
            let Ok(dec) = FixedDecimal::from_json_value(val) else {
                return (
                    None,
                    ConversionCellStatus::Failed,
                    Some("not_a_number".to_owned()),
                );
            };
            let rounded = match dec.rescale(0, RoundingMode::HalfUp) {
                Ok(r) => r,
                Err(_) => {
                    return (
                        None,
                        ConversionCellStatus::Failed,
                        Some("number_overflow".to_owned()),
                    );
                }
            };
            let Ok(as_i64) = i64::try_from(rounded.mantissa) else {
                return (
                    None,
                    ConversionCellStatus::Failed,
                    Some("integer_overflow".to_owned()),
                );
            };
            let cand = Value::Number(as_i64.into());
            match validate_and_canonicalize_value(to_field, &cand, None) {
                Ok(Some(canon)) => {
                    let is_frac_lossy =
                        dec.checked_cmp(rounded).ok() != Some(std::cmp::Ordering::Equal);
                    if is_frac_lossy {
                        return (
                            Some(canon),
                            ConversionCellStatus::Lossy,
                            Some("fractional_part_rounded".to_owned()),
                        );
                    }
                    if let Some(s) = val.as_str().map(str::trim) {
                        let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
                        if unsigned.len() > 1
                            && unsigned.starts_with('0')
                            && !unsigned.starts_with("0.")
                        {
                            return (
                                Some(canon),
                                ConversionCellStatus::Lossy,
                                Some("leading_zeros_dropped".to_owned()),
                            );
                        }
                    }
                    return (Some(canon), ConversionCellStatus::Ok, None);
                }
                _ => {
                    return (
                        None,
                        ConversionCellStatus::Failed,
                        Some("out_of_range".to_owned()),
                    );
                }
            }
        }
        // currency -> decimal (lossy: currency code dropped)
        ("currency", "decimal") => {
            let Some(amt) = val.get("amount") else {
                return (
                    None,
                    ConversionCellStatus::Failed,
                    Some("invalid_currency".to_owned()),
                );
            };
            match validate_and_canonicalize_value(to_field, amt, None) {
                Ok(Some(canon)) => {
                    return (
                        Some(canon),
                        ConversionCellStatus::Lossy,
                        Some("currency_code_dropped".to_owned()),
                    );
                }
                _ => {
                    return (
                        None,
                        ConversionCellStatus::Failed,
                        Some("decimal_invalid".to_owned()),
                    );
                }
            }
        }
        // datetime -> date (lossy: time and timezone dropped)
        ("datetime", "date") => {
            if let Some(s) = val.as_str()
                && s.len() >= 10
                && let Ok(d) = validate_pure_date(&s[..10])
            {
                return (
                    Some(Value::String(d)),
                    ConversionCellStatus::Lossy,
                    Some("time_and_timezone_dropped".to_owned()),
                );
            }
            return (
                None,
                ConversionCellStatus::Failed,
                Some("date_invalid".to_owned()),
            );
        }
        // single_select / status -> multi_select
        ("single_select" | "status", "multi_select") => {
            if let Some(id) = val.as_str() {
                let arr = Value::Array(vec![Value::String(id.to_owned())]);
                if let Ok(Some(canon)) = validate_and_canonicalize_value(to_field, &arr, None) {
                    return (Some(canon), ConversionCellStatus::Ok, None);
                }
            }
            return (
                None,
                ConversionCellStatus::Failed,
                Some("option_not_found".to_owned()),
            );
        }
        // multi_select -> single_select / status (lossy if >1 option selected)
        ("multi_select", "single_select" | "status") => {
            if let Some(arr) = val.as_array()
                && let Some(first) = arr.first()
                && let Ok(Some(canon)) = validate_and_canonicalize_value(to_field, first, None)
            {
                if arr.len() > 1 {
                    return (
                        Some(canon),
                        ConversionCellStatus::Lossy,
                        Some("extra_selections_dropped".to_owned()),
                    );
                }
                return (Some(canon), ConversionCellStatus::Ok, None);
            }
            return (
                None,
                ConversionCellStatus::Failed,
                Some("option_not_found".to_owned()),
            );
        }
        _ => {}
    }

    // Fallback: attempt direct validation against target field type
    match validate_and_canonicalize_value(to_field, val, None) {
        Ok(Some(canon)) => (Some(canon), ConversionCellStatus::Ok, None),
        Ok(None) => (None, ConversionCellStatus::Ok, None),
        Err(e) => (None, ConversionCellStatus::Failed, Some(e.to_string())),
    }
}

pub fn preview_field_type_conversion(
    conn: &Connection,
    table_id: i64,
    field: &FieldDef,
    to_type: &str,
    to_config: Option<Value>,
) -> Result<TypeConversionPreview, TableError> {
    if is_system_readonly_field(&field.field_type) || is_system_readonly_field(to_type) {
        return Err(TableError::Validation(
            "table.field.convert_system_forbidden".to_owned(),
        ));
    }
    let mut target_field = field.clone();
    let saved_sensitive_policy = target_field.config.get("sensitive_policy").cloned();
    target_field.field_type = to_type.to_owned();
    if let Some(cfg) = to_config {
        target_field.config = cfg;
    }
    if let Some(policy_val) = saved_sensitive_policy {
        if !target_field.config.is_object() {
            target_field.config = Value::Object(Map::new());
        }
        if let Some(obj) = target_field.config.as_object_mut() {
            obj.insert("sensitive_policy".to_owned(), policy_val);
        }
    }
    normalize_select_config(&target_field.field_type, &mut target_field.config)?;

    let mut stmt = conn.prepare(
        "SELECT record_uid, values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([table_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;

    let mut total_records = 0usize;
    let mut non_empty_count = 0usize;
    let mut success_count = 0usize;
    let mut lossy_count = 0usize;
    let mut failed_count = 0usize;
    let mut samples = Vec::new();

    for row in rows {
        let (ruid, raw) = row?;
        total_records += 1;
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(old_val) = map.get(&field.field_uid) else {
            continue;
        };
        if old_val.is_null() {
            continue;
        }
        non_empty_count += 1;
        let (new_val, status, reason) =
            convert_cell_value(old_val, &field.field_type, &target_field);
        match status {
            ConversionCellStatus::Ok => success_count += 1,
            ConversionCellStatus::Lossy => lossy_count += 1,
            ConversionCellStatus::Failed => failed_count += 1,
        }
        if samples.len() < MAX_PREVIEW_SAMPLES {
            samples.push(ConversionSample {
                record_uid: ruid,
                old_value: old_val.clone(),
                new_value: new_val,
                status,
                reason,
            });
        }
    }

    Ok(TypeConversionPreview {
        field_uid: field.field_uid.clone(),
        from_type: field.field_type.clone(),
        to_type: to_type.to_owned(),
        total_records,
        non_empty_count,
        success_count,
        lossy_count,
        failed_count,
        samples,
    })
}

/// Commit a field type conversion inside a transaction.
/// - `AbortOnFailure`: if any record fails conversion, returns `Err(TableError::Validation("table.field.conversion_failed"))`
///   and rolls back so old field type and ALL old values remain 100% intact.
/// - `PreserveFailedCells`: converts valid/lossy cells and preserves untouched old values on failed rows (never silently clears).
#[allow(clippy::too_many_arguments)]
pub fn commit_field_type_conversion_in_tx(
    conn: &Connection,
    table_id: i64,
    field: &FieldDef,
    to_type: &str,
    to_config: Option<Value>,
    failure_mode: ConversionFailureMode,
    actor_uid: &str,
    now_ms: i64,
) -> Result<TypeConversionCommitResult, TableError> {
    if is_system_readonly_field(&field.field_type) || is_system_readonly_field(to_type) {
        return Err(TableError::Validation(
            "table.field.convert_system_forbidden".to_owned(),
        ));
    }
    let mut target_field = field.clone();
    let saved_sensitive_policy = target_field.config.get("sensitive_policy").cloned();
    target_field.field_type = to_type.to_owned();
    if let Some(cfg) = to_config {
        target_field.config = cfg;
    }
    if let Some(policy_val) = saved_sensitive_policy {
        if !target_field.config.is_object() {
            target_field.config = Value::Object(Map::new());
        }
        if let Some(obj) = target_field.config.as_object_mut() {
            obj.insert("sensitive_policy".to_owned(), policy_val);
        }
    }
    normalize_select_config(&target_field.field_type, &mut target_field.config)?;

    let mut stmt = conn.prepare(
        "SELECT id, record_uid, values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL ORDER BY id ASC",
    )?;
    let records: Vec<(i64, String, String)> = stmt
        .query_map([table_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut converted_count = 0usize;
    let mut lossy_count = 0usize;
    let mut preserved_record_uids = Vec::new();
    let mut pending_updates: Vec<(i64, String)> = Vec::new();

    for (rec_id, ruid, raw) in records {
        let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(old_val) = map.get(&field.field_uid).cloned() else {
            continue;
        };
        if old_val.is_null() {
            continue;
        }
        let (new_val, status, _) = convert_cell_value(&old_val, &field.field_type, &target_field);
        match status {
            ConversionCellStatus::Ok => {
                if let Some(nv) = new_val {
                    map.insert(field.field_uid.clone(), nv);
                    converted_count += 1;
                    pending_updates.push((
                        rec_id,
                        serde_json::to_string(&Value::Object(map))
                            .unwrap_or_else(|_| "{}".to_owned()),
                    ));
                }
            }
            ConversionCellStatus::Lossy => {
                if let Some(nv) = new_val {
                    map.insert(field.field_uid.clone(), nv);
                    lossy_count += 1;
                    converted_count += 1;
                    pending_updates.push((
                        rec_id,
                        serde_json::to_string(&Value::Object(map))
                            .unwrap_or_else(|_| "{}".to_owned()),
                    ));
                }
            }
            ConversionCellStatus::Failed => {
                if failure_mode == ConversionFailureMode::AbortOnFailure {
                    return Err(TableError::Validation(format!(
                        "table.field.conversion_failed:{ruid}"
                    )));
                }
                // PreserveFailedCells: leave old_val untouched in values_json (never clear!)
                preserved_record_uids.push(ruid);
            }
        }
    }

    for (rec_id, next_json) in pending_updates {
        conn.execute(
            "UPDATE tbl_records SET values_json = ?1, version = version + 1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
            params![next_json, actor_uid, now_ms, rec_id],
        )?;
    }

    let next_cfg_json =
        serde_json::to_string(&target_field.config).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "UPDATE tbl_fields SET field_type = ?1, config_json = ?2, updated_at_ms = ?3
         WHERE table_id = ?4 AND field_uid = ?5 AND deleted_at_ms IS NULL",
        params![to_type, next_cfg_json, now_ms, table_id, field.field_uid],
    )?;
    conn.execute(
        "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![actor_uid, now_ms, table_id],
    )?;
    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;

    Ok(TypeConversionCommitResult {
        field_uid: field.field_uid.clone(),
        from_type: field.field_type.clone(),
        to_type: to_type.to_owned(),
        schema_version,
        converted_count,
        lossy_count,
        preserved_failed_count: preserved_record_uids.len(),
        preserved_record_uids,
    })
}

// ============================================================================
// T064: Generic Field Dependency Registry & Safe Field Deletion Preview/Replace
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDependency {
    pub dep_uid: String,
    pub field_uid: String,
    pub consumer_kind: String,
    pub dep_type: String,
    pub consumer_uid: String,
    pub consumer_name: String,
    pub detail: Value,
    pub created_at_ms: i64,
}

pub fn derive_dep_type(consumer_kind: &str, detail: &Value) -> String {
    if let Some(explicit) = detail
        .get("dep_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return explicit.to_owned();
    }
    match detail.get("kind").and_then(Value::as_str) {
        Some("ai_fill") => "ai_autofill".to_owned(),
        Some("automation_rule") => "automation_rule".to_owned(),
        _ => consumer_kind.to_owned(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDeletePreview {
    pub field_uid: String,
    pub field_name: String,
    pub is_primary: bool,
    pub non_empty_record_count: i64,
    pub dependencies: Vec<FieldDependency>,
    pub can_delete_directly: bool,
    pub replacement_candidates: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDeleteResult {
    pub deleted_field_uid: String,
    pub replaced_with_field_uid: Option<String>,
    pub rebound_dependency_count: usize,
    pub schema_version: i64,
}

/// Register a consumer dependency on a field (used by T069 filters/sorts/groups, T071 views,
/// T075 relations, T077/T079 formulas, automations, etc.).
#[allow(clippy::too_many_arguments)]
pub fn register_field_dependency(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
    consumer_kind: &str,
    consumer_uid: &str,
    consumer_name: &str,
    detail: &Value,
    now_ms: i64,
) -> Result<String, TableError> {
    let dep_uid = new_uid("fdep");
    let detail_json = serde_json::to_string(detail).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "INSERT INTO tbl_field_dependencies
         (dep_uid, table_id, field_uid, consumer_kind, consumer_uid, consumer_name, detail_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(table_id, field_uid, consumer_kind, consumer_uid)
         DO UPDATE SET consumer_name = excluded.consumer_name, detail_json = excluded.detail_json",
        params![
            dep_uid,
            table_id,
            field_uid,
            consumer_kind,
            consumer_uid,
            consumer_name.trim(),
            detail_json,
            now_ms,
        ],
    )?;
    let actual_uid: String = conn.query_row(
        "SELECT dep_uid FROM tbl_field_dependencies
         WHERE table_id = ?1 AND field_uid = ?2 AND consumer_kind = ?3 AND consumer_uid = ?4",
        params![table_id, field_uid, consumer_kind, consumer_uid],
        |r| r.get(0),
    )?;
    Ok(actual_uid)
}

pub fn unregister_consumer_dependencies(
    conn: &Connection,
    consumer_kind: &str,
    consumer_uid: &str,
) -> Result<usize, TableError> {
    let n = conn.execute(
        "DELETE FROM tbl_field_dependencies WHERE consumer_kind = ?1 AND consumer_uid = ?2",
        params![consumer_kind, consumer_uid],
    )?;
    Ok(n)
}

pub fn list_field_dependencies(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
) -> Result<Vec<FieldDependency>, TableError> {
    let mut stmt = conn.prepare(
        "SELECT dep_uid, field_uid, consumer_kind, consumer_uid, consumer_name, detail_json, created_at_ms
         FROM tbl_field_dependencies
         WHERE table_id = ?1 AND field_uid = ?2
         ORDER BY id ASC",
    )?;
    let rows = stmt
        .query_map(params![table_id, field_uid], |r| {
            let raw_consumer_kind: String = r.get(2)?;
            let detail_str: String = r.get(5)?;
            let detail: Value = serde_json::from_str(&detail_str).unwrap_or_else(|_| json!({}));
            let dep_type = derive_dep_type(&raw_consumer_kind, &detail);
            Ok(FieldDependency {
                dep_uid: r.get(0)?,
                field_uid: r.get(1)?,
                consumer_kind: dep_type.clone(),
                dep_type,
                consumer_uid: r.get(3)?,
                consumer_name: r.get(4)?,
                detail,
                created_at_ms: r.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Preview impact of deleting a field WITHOUT mutating any data.
pub fn preview_delete_field(
    conn: &Connection,
    table_id: i64,
    fields: &[FieldDef],
    field_uid: &str,
) -> Result<FieldDeletePreview, TableError> {
    let field = fields
        .iter()
        .find(|f| f.field_uid == field_uid)
        .ok_or_else(|| TableError::NotFound("table.field.not_found".to_owned()))?;
    let deps = list_field_dependencies(conn, table_id, field_uid)?;

    let mut stmt = conn.prepare(
        "SELECT values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let mut non_empty = 0i64;
    let rows = stmt.query_map([table_id], |r| r.get::<_, String>(0))?;
    for row in rows {
        let raw = row?;
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
            && map.get(field_uid).is_some_and(|v| !v.is_null())
        {
            non_empty += 1;
        }
    }

    let replacement_candidates: Vec<String> = fields
        .iter()
        .filter(|f| f.field_uid != field_uid && !is_system_readonly_field(&f.field_type))
        .map(|f| f.field_uid.clone())
        .collect();

    Ok(FieldDeletePreview {
        field_uid: field.field_uid.clone(),
        field_name: field.name.clone(),
        is_primary: field.is_primary,
        non_empty_record_count: non_empty,
        can_delete_directly: !field.is_primary && deps.is_empty(),
        dependencies: deps,
        replacement_candidates,
    })
}

/// Delete a field safely inside a write transaction.
/// - Requires `confirm == true` (unconfirmed calls mutate zero data).
/// - Refuses deleting the primary field (`table.field.cannot_delete_primary`).
/// - If dependencies exist: requires `replacement_field_uid` (rebinds all dependencies to replacement)
///   OR returns `TableError::Conflict("table.field.has_dependencies")` so caller can replace or cancel.
#[allow(clippy::too_many_arguments)]
pub fn delete_field_in_tx(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
    confirm: bool,
    replacement_field_uid: Option<&str>,
    actor_uid: &str,
    now_ms: i64,
) -> Result<FieldDeleteResult, TableError> {
    if !confirm {
        return Err(TableError::Validation(
            "table.field.delete_confirmation_required".to_owned(),
        ));
    }
    let row: Option<(i64, bool)> = conn
        .query_row(
            "SELECT id, is_primary FROM tbl_fields
             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, field_uid],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    let Some((field_id, is_primary)) = row else {
        return Err(TableError::NotFound("table.field.not_found".to_owned()));
    };
    if is_primary {
        return Err(TableError::Conflict(
            "table.field.cannot_delete_primary".to_owned(),
        ));
    }

    let deps = list_field_dependencies(conn, table_id, field_uid)?;
    let mut rebound = 0usize;
    let mut replaced_with: Option<String> = None;
    let mut recalc_targets: Vec<(i64, String, bool)> = Vec::new(); // (target_table_id, seed_field_uid, include_seed)
    let project_id: i64 = conn.query_row(
        "SELECT project_id FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;

    if !deps.is_empty() {
        let Some(rep_uid) = replacement_field_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(TableError::Conflict(
                "table.field.has_dependencies".to_owned(),
            ));
        };
        if rep_uid == field_uid {
            return Err(TableError::Validation(
                "table.field.replacement_same".to_owned(),
            ));
        }
        let rep_field_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM tbl_fields
                 WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                params![table_id, rep_uid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(rep_field_id) = rep_field_id else {
            return Err(TableError::NotFound(
                "table.field.replacement_not_found".to_owned(),
            ));
        };

        let mut formula_consumers: HashSet<String> = HashSet::new();
        let mut view_consumers: HashSet<String> = HashSet::new();
        let mut derived_consumers: HashSet<(String, String)> = HashSet::new();

        for dep in &deps {
            // If consumer already depends on rep_uid, remove duplicate; otherwise rebind in place.
            let db_consumer_kind = match dep.consumer_kind.as_str() {
                "automation_rule" | "ai_autofill" => "automation",
                other => other,
            };
            let already: i64 = conn.query_row(
                "SELECT COUNT(1) FROM tbl_field_dependencies
                 WHERE table_id = ?1 AND field_uid = ?2 AND consumer_kind = ?3 AND consumer_uid = ?4",
                params![table_id, rep_uid, db_consumer_kind, dep.consumer_uid],
                |r| r.get(0),
            )?;
            if already > 0 {
                conn.execute(
                    "DELETE FROM tbl_field_dependencies WHERE dep_uid = ?1",
                    [&dep.dep_uid],
                )?;
            } else {
                conn.execute(
                    "UPDATE tbl_field_dependencies SET field_uid = ?1 WHERE dep_uid = ?2",
                    params![rep_uid, dep.dep_uid],
                )?;
            }
            if dep.consumer_kind == "formula" {
                formula_consumers.insert(dep.consumer_uid.clone());
            } else if crate::table_views::VIEW_DEPENDENCY_CONSUMER_KINDS
                .contains(&dep.consumer_kind.as_str())
            {
                view_consumers.insert(dep.consumer_uid.clone());
            } else if matches!(dep.consumer_kind.as_str(), "lookup" | "rollup") {
                derived_consumers.insert((dep.consumer_kind.clone(), dep.consumer_uid.clone()));
            }
            rebound += 1;
        }

        // 1. Rewrite formula consumers (AST, canonical/display expression, config_json, tbl_formula_deps)
        for formula_uid in formula_consumers {
            if let Some((f_table_id, f_uid)) =
                crate::table_formula::rewrite_formula_field_reference_in_tx(
                    conn,
                    project_id,
                    &formula_uid,
                    field_id,
                    field_uid,
                    rep_field_id,
                    rep_uid,
                    actor_uid,
                    now_ms,
                )?
            {
                recalc_targets.push((f_table_id, f_uid, true));
            }
        }

        // 2. Rewrite view consumers (filter, sorts, groups, kanban, calendar, gallery, form)
        for view_uid in view_consumers {
            let vrow: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT id, name, config_json FROM tbl_views
                     WHERE table_id = ?1 AND view_uid = ?2 AND deleted_at_ms IS NULL",
                    params![table_id, view_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((view_id, view_name, cfg_json)) = vrow
                && let Ok(mut cfg) =
                    serde_json::from_str::<crate::table_views::ViewConfig>(&cfg_json)
            {
                if crate::table_views::replace_field_in_view_config(&mut cfg, field_uid, rep_uid) {
                    let next_json = serde_json::to_string(&cfg).unwrap_or(cfg_json);
                    conn.execute(
                        "UPDATE tbl_views
                         SET config_json = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE id = ?4",
                        params![next_json, actor_uid, now_ms, view_id],
                    )?;
                }
                crate::table_views::sync_view_field_dependencies_in_tx(
                    conn, table_id, &view_uid, &view_name, &cfg, now_ms,
                )
                .map_err(|e| TableError::Conflict(e.to_string()))?;
            }
        }

        // 3. Rewrite lookup / rollup consumers (same-table or cross-table!)
        let mut bumped_remote_tables: HashSet<i64> = HashSet::new();
        for (dep_kind, consumer_uid) in derived_consumers {
            let crow: Option<(i64, i64, String)> = conn
                .query_row(
                    "SELECT f.id, f.table_id, f.config_json
                     FROM tbl_fields f
                     JOIN tbl_tables t ON t.id = f.table_id
                     WHERE t.project_id = ?1
                       AND f.field_uid = ?2
                       AND f.deleted_at_ms IS NULL",
                    params![project_id, consumer_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((consumer_field_id, consumer_table_id, cfg_json)) = crow {
                let mut cfg_val: Value =
                    serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
                let mut cfg_changed = false;
                if let Some(obj) = cfg_val.as_object_mut() {
                    if obj.get("target_field_uid").and_then(Value::as_str) == Some(field_uid) {
                        obj.insert(
                            "target_field_uid".to_owned(),
                            Value::String(rep_uid.to_owned()),
                        );
                        cfg_changed = true;
                    }
                    if obj.get("relation_field_uid").and_then(Value::as_str) == Some(field_uid) {
                        obj.insert(
                            "relation_field_uid".to_owned(),
                            Value::String(rep_uid.to_owned()),
                        );
                        cfg_changed = true;
                    }
                }
                if cfg_changed {
                    let next_cfg_json = serde_json::to_string(&cfg_val).unwrap_or(cfg_json);
                    conn.execute(
                        "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![next_cfg_json, now_ms, consumer_field_id],
                    )?;
                    if consumer_table_id != table_id
                        && bumped_remote_tables.insert(consumer_table_id)
                    {
                        conn.execute(
                            "UPDATE tbl_tables
                             SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2
                             WHERE id = ?3",
                            params![actor_uid, now_ms, consumer_table_id],
                        )?;
                    }
                }
                // Update `tbl_formula_deps` rows pointing to old field_id -> rep_field_id
                let dep_kinds_to_check: [&str; 2] = [dep_kind.as_str(), "relation"];
                for dk in dep_kinds_to_check {
                    let exists_new: i64 = conn.query_row(
                        "SELECT COUNT(1) FROM tbl_formula_deps
                         WHERE consumer_field_id = ?1 AND dependency_field_id = ?2 AND dep_kind = ?3",
                        params![consumer_field_id, rep_field_id, dk],
                        |r| r.get(0),
                    )?;
                    if exists_new > 0 {
                        conn.execute(
                            "DELETE FROM tbl_formula_deps
                             WHERE consumer_field_id = ?1 AND dependency_field_id = ?2 AND dep_kind = ?3",
                            params![consumer_field_id, field_id, dk],
                        )?;
                    } else {
                        conn.execute(
                            "UPDATE tbl_formula_deps
                             SET dependency_field_id = ?1, dependency_field_uid = ?2
                             WHERE consumer_field_id = ?3 AND dependency_field_id = ?4 AND dep_kind = ?5",
                            params![rep_field_id, rep_uid, consumer_field_id, field_id, dk],
                        )?;
                    }
                }
                recalc_targets.push((consumer_table_id, consumer_uid, false));
            }
        }

        replaced_with = Some(rep_uid.to_owned());
    }

    conn.execute(
        "UPDATE tbl_fields SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE id = ?2",
        params![now_ms, field_id],
    )?;
    conn.execute(
        "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND field_id = ?2",
        params![table_id, field_id],
    )?;
    conn.execute(
        "DELETE FROM tbl_field_dependencies
         WHERE consumer_kind IN ('relation', 'lookup', 'rollup', 'formula')
           AND consumer_uid = ?1",
        [field_uid],
    )?;
    conn.execute(
        "DELETE FROM tbl_formula_deps WHERE consumer_field_id = ?1",
        [field_id],
    )?;
    conn.execute(
        "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![actor_uid, now_ms, table_id],
    )?;

    // Recalculate rewritten formulas and any formulas downstream of rewritten lookups/rollups.
    for (target_tid, seed_uid, include_seed) in recalc_targets {
        crate::table_formula::recalc_downstream_formulas_in_tx(
            conn,
            project_id,
            target_tid,
            std::slice::from_ref(&seed_uid),
            None,
            include_seed,
            now_ms,
        )?;
    }

    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;
    Ok(FieldDeleteResult {
        deleted_field_uid: field_uid.to_owned(),
        replaced_with_field_uid: replaced_with,
        rebound_dependency_count: rebound,
        schema_version,
    })
}

// ============================================================================
// T064: Sensitive Column Permissions (View / Edit / Export / Outbound / Model / Agent)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldAccessChannel {
    View,
    Edit,
    Export,
    Outbound,
    Model,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Human,
    Agent,
    Model,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SensitiveColumnPolicy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub classification: String,
    #[serde(default)]
    pub allow_view_roles: Vec<String>,
    #[serde(default)]
    pub allow_edit_roles: Vec<String>,
    #[serde(default)]
    pub allow_export_roles: Vec<String>,
    #[serde(default)]
    pub allow_view_subjects: Vec<String>,
    #[serde(default)]
    pub allow_edit_subjects: Vec<String>,
    #[serde(default)]
    pub allow_export_subjects: Vec<String>,
    /// Whether this sensitive column may leave via outbound delivery / external webhook / external share.
    #[serde(default)]
    pub allow_outbound: bool,
    /// Whether built-in AI models may see this column in context.
    #[serde(default)]
    pub allow_model: bool,
    /// Whether external Agents (REST/MCP) may see this column.
    #[serde(default)]
    pub allow_agent: bool,
    /// Optional explicit allowlist of `agent_uid`s allowed to view this column.
    #[serde(default)]
    pub allow_agent_subjects: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FieldAccessContext {
    pub subject_uid: String,
    pub subject_kind: SubjectKind,
    pub project_role: Option<String>,
    pub team_role: Option<String>,
    pub channel: FieldAccessChannel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensitiveAccessError {
    pub field_uid: String,
    pub channel: FieldAccessChannel,
}

impl fmt::Display for SensitiveAccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "sensitive column access denied for field {} on channel {:?}",
            self.field_uid, self.channel
        )
    }
}

impl std::error::Error for SensitiveAccessError {}

pub fn extract_sensitive_policy(field: &FieldDef) -> SensitiveColumnPolicy {
    field
        .config
        .get("sensitive_policy")
        .and_then(|v| serde_json::from_value::<SensitiveColumnPolicy>(v.clone()).ok())
        .unwrap_or_default()
}

fn subject_matches_lists(ctx: &FieldAccessContext, roles: &[String], subjects: &[String]) -> bool {
    if subjects.iter().any(|s| s == &ctx.subject_uid) {
        return true;
    }
    if let Some(ref pr) = ctx.project_role
        && roles.iter().any(|r| r == pr)
    {
        return true;
    }
    if let Some(ref tr) = ctx.team_role
        && roles.iter().any(|r| {
            r == tr
                || (tr == "root_admin" && r == "team_owner")
                || (tr == "team_owner" && r == "root_admin")
        })
    {
        return true;
    }
    false
}

/// Evaluate whether `ctx` may access `field` on `ctx.channel`.
pub fn can_access_field(field: &FieldDef, ctx: &FieldAccessContext) -> bool {
    let policy = extract_sensitive_policy(field);
    if !policy.enabled {
        return true;
    }

    let is_human_root_admin =
        ctx.subject_kind == SubjectKind::Human && ctx.team_role.as_deref() == Some("root_admin");

    // Channel/subject-kind strict gates
    if ctx.channel == FieldAccessChannel::Model || ctx.subject_kind == SubjectKind::Model {
        if !policy.allow_model {
            return false;
        }
        // If invoked on behalf of a human subject, they must also be authorized to view the column.
        if ctx.subject_kind == SubjectKind::Human {
            if is_human_root_admin {
                return true;
            }
            let can_human_view =
                subject_matches_lists(ctx, &policy.allow_view_roles, &policy.allow_view_subjects)
                    || subject_matches_lists(
                        ctx,
                        &policy.allow_edit_roles,
                        &policy.allow_edit_subjects,
                    );
            return can_human_view;
        }
        return true;
    }

    if ctx.channel == FieldAccessChannel::Agent || ctx.subject_kind == SubjectKind::Agent {
        let agent_allowed = policy.allow_agent
            || policy
                .allow_agent_subjects
                .iter()
                .any(|s| s == &ctx.subject_uid);
        if !agent_allowed {
            return false;
        }
        // If invoked on behalf of a human subject, they must also be authorized to view the column.
        if ctx.subject_kind == SubjectKind::Human {
            if is_human_root_admin {
                return true;
            }
            let can_human_view =
                subject_matches_lists(ctx, &policy.allow_view_roles, &policy.allow_view_subjects)
                    || subject_matches_lists(
                        ctx,
                        &policy.allow_edit_roles,
                        &policy.allow_edit_subjects,
                    );
            return can_human_view;
        }
        return true;
    }

    match ctx.channel {
        FieldAccessChannel::View => {
            is_human_root_admin
                || subject_matches_lists(ctx, &policy.allow_view_roles, &policy.allow_view_subjects)
                || subject_matches_lists(ctx, &policy.allow_edit_roles, &policy.allow_edit_subjects)
        }
        FieldAccessChannel::Edit => {
            is_human_root_admin
                || subject_matches_lists(ctx, &policy.allow_edit_roles, &policy.allow_edit_subjects)
        }
        FieldAccessChannel::Export => {
            is_human_root_admin
                || subject_matches_lists(
                    ctx,
                    &policy.allow_export_roles,
                    &policy.allow_export_subjects,
                )
        }
        FieldAccessChannel::Outbound => {
            policy.allow_outbound
                && (is_human_root_admin
                    || subject_matches_lists(
                        ctx,
                        &policy.allow_export_roles,
                        &policy.allow_export_subjects,
                    ))
        }
        FieldAccessChannel::Model | FieldAccessChannel::Agent => unreachable!(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedactionMode {
    /// Completely omit unauthorized keys from the JSON payload (required for Export, Outbound, Model, Agent).
    Omit,
    /// Replace unauthorized keys with `{ "__redacted": true }` sentinel for UI display (zero raw value leak).
    UiSentinel,
}

/// Redact unauthorized sensitive columns from a record's values map.
/// Returns the list of redacted `field_uid`s.
pub fn redact_record_for_channel(
    fields: &[FieldDef],
    values: &mut Map<String, Value>,
    ctx: &FieldAccessContext,
    mode: RedactionMode,
) -> Vec<String> {
    let mut redacted = Vec::new();
    for f in fields {
        if !can_access_field(f, ctx) {
            let had_val = values.remove(&f.field_uid).is_some();
            redacted.push(f.field_uid.clone());
            if mode == RedactionMode::UiSentinel && had_val {
                values.insert(
                    f.field_uid.clone(),
                    json!({ "__redacted": true, "reason": "sensitive_column" }),
                );
            }
        }
    }
    redacted
}

/// Reject any record write that attempts to modify a sensitive column without `Edit` permission.
pub fn check_sensitive_edit_permissions(
    fields: &[FieldDef],
    patched_keys: &Map<String, Value>,
    ctx: &FieldAccessContext,
) -> Result<(), SensitiveAccessError> {
    let mut edit_ctx = ctx.clone();
    edit_ctx.channel = FieldAccessChannel::Edit;
    for f in fields {
        if patched_keys.contains_key(&f.field_uid) && !can_access_field(f, &edit_ctx) {
            return Err(SensitiveAccessError {
                field_uid: f.field_uid.clone(),
                channel: FieldAccessChannel::Edit,
            });
        }
    }
    Ok(())
}

// ============================================================================
// Comprehensive Pure-Rust + In-Memory SQLite Unit Tests (T061–T064)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MIGRATIONS, run_migrations};

    fn make_field(uid: &str, ft: &str, config: Value) -> FieldDef {
        FieldDef {
            field_uid: uid.to_owned(),
            name: uid.to_owned(),
            field_type: ft.to_owned(),
            description: String::new(),
            position: 0,
            is_primary: false,
            is_required: false,
            is_unique: false,
            is_indexed: false,
            default_value: None,
            config,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    fn setup_mem_db() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        run_migrations(&mut conn, MIGRATIONS, None).unwrap();
        conn
    }

    #[test]
    fn t061_text_preserves_leading_zeros_and_long_ids() {
        let f = make_field("fld_code", "text", json!({"multiline": false}));
        let v1 = validate_and_canonicalize_value(&f, &json!("0009182736455647382910"), None)
            .unwrap()
            .unwrap();
        assert_eq!(v1, json!("0009182736455647382910"));
        assert!(validate_and_canonicalize_value(&f, &json!("line1\nline2"), None).is_err());

        let fm = make_field("fld_notes", "text", json!({"multiline": true}));
        assert_eq!(
            validate_and_canonicalize_value(&fm, &json!("line1\nline2"), None)
                .unwrap()
                .unwrap(),
            json!("line1\nline2")
        );
    }

    #[test]
    fn t061_url_email_phone_validation() {
        let furl = make_field("f_url", "url", json!({}));
        assert_eq!(
            validate_and_canonicalize_value(&furl, &json!("HTTPS://example.com/path?a=1"), None)
                .unwrap()
                .unwrap(),
            json!("https://example.com/path?a=1")
        );
        assert!(
            validate_and_canonicalize_value(&furl, &json!("javascript:alert(1)"), None).is_err()
        );

        let fmail = make_field("f_mail", "email", json!({}));
        assert_eq!(
            validate_and_canonicalize_value(&fmail, &json!("Alice@Example.COM"), None)
                .unwrap()
                .unwrap(),
            json!("Alice@example.com")
        );
        assert!(validate_and_canonicalize_value(&fmail, &json!("bad@@mail.com"), None).is_err());

        let fphone = make_field("f_phone", "phone", json!({}));
        assert_eq!(
            validate_and_canonicalize_value(&fphone, &json!("010-0088-6600"), None)
                .unwrap()
                .unwrap(),
            json!("010-0088-6600")
        );
        assert!(validate_and_canonicalize_value(&fphone, &json!("123"), None).is_err());
    }

    #[test]
    fn t061_fixed_decimal_rounding_modes_and_bounds() {
        // HalfUp
        assert_eq!(
            FixedDecimal::parse("2.5")
                .unwrap()
                .rescale(0, RoundingMode::HalfUp)
                .unwrap()
                .to_canonical_string(),
            "3"
        );
        assert_eq!(
            FixedDecimal::parse("-2.5")
                .unwrap()
                .rescale(0, RoundingMode::HalfUp)
                .unwrap()
                .to_canonical_string(),
            "-3"
        );
        // HalfEven
        assert_eq!(
            FixedDecimal::parse("2.5")
                .unwrap()
                .rescale(0, RoundingMode::HalfEven)
                .unwrap()
                .to_canonical_string(),
            "2"
        );
        assert_eq!(
            FixedDecimal::parse("3.5")
                .unwrap()
                .rescale(0, RoundingMode::HalfEven)
                .unwrap()
                .to_canonical_string(),
            "4"
        );
        assert_eq!(
            FixedDecimal::parse("-2.5")
                .unwrap()
                .rescale(0, RoundingMode::HalfEven)
                .unwrap()
                .to_canonical_string(),
            "-2"
        );
        // Floor & Ceil on negative
        assert_eq!(
            FixedDecimal::parse("-1.2")
                .unwrap()
                .rescale(0, RoundingMode::Floor)
                .unwrap()
                .to_canonical_string(),
            "-2"
        );
        assert_eq!(
            FixedDecimal::parse("-1.2")
                .unwrap()
                .rescale(0, RoundingMode::Ceil)
                .unwrap()
                .to_canonical_string(),
            "-1"
        );
        // Classic IEEE-754 trap: 0.1 + 0.2 == 0.30 exact
        let sum = FixedDecimal::parse("0.1")
            .unwrap()
            .checked_add(FixedDecimal::parse("0.2").unwrap())
            .unwrap()
            .rescale(2, RoundingMode::HalfUp)
            .unwrap();
        assert_eq!(sum.to_canonical_string(), "0.30");
    }

    #[test]
    fn t061_currency_grouped_sum_rejects_cross_currency_without_fx() {
        let cfg = json!({ "default_currency": "CNY", "scale": 2, "rounding": "half_up" });
        let vals = vec![
            json!({ "amount": "100.10", "currency": "CNY" }),
            json!({ "amount": "200.20", "currency": "CNY" }),
            json!({ "amount": "30.00", "currency": "USD" }),
        ];

        // Rejects single total without FX rates
        assert!(aggregate_currency_values(&vals, &cfg, Some("CNY"), true).is_err());

        // Grouped sum works and reports mixed_currencies=true with grand_total=None
        let grouped = aggregate_currency_values(&vals, &cfg, None, false).unwrap();
        assert!(grouped.mixed_currencies);
        assert_eq!(grouped.grand_total, None);
        assert_eq!(
            grouped.sums_by_currency.get("CNY").map(String::as_str),
            Some("300.30")
        );
        assert_eq!(
            grouped.sums_by_currency.get("USD").map(String::as_str),
            Some("30.00")
        );
        assert_eq!(
            grouped.error_code.as_deref(),
            Some("table.currency.mixed_currency_sum_forbidden")
        );

        // With explicit FX rate configured, exact conversion succeeds
        let cfg_fx = json!({
            "default_currency": "CNY",
            "scale": 2,
            "fx_rates": { "USD->CNY": "7.20" }
        });
        let converted = aggregate_currency_values(&vals, &cfg_fx, Some("CNY"), true).unwrap();
        assert_eq!(
            converted.grand_total,
            Some(CurrencyValue {
                amount: "516.30".to_owned(),
                currency: "CNY".to_owned()
            })
        );
    }

    #[test]
    fn t062_pure_date_timezone_invariant_datetime_and_duration() {
        let d = validate_pure_date("2024-02-29").unwrap();
        assert_eq!(format_pure_date_for_timezone(&d, "UTC"), "2024-02-29");
        assert_eq!(
            format_pure_date_for_timezone(&d, "Asia/Shanghai"),
            "2024-02-29"
        );
        assert_eq!(
            format_pure_date_for_timezone(&d, "America/New_York"),
            "2024-02-29"
        );
        assert!(validate_pure_date("2025-02-29").is_err());
        assert!(validate_pure_date("2026-05-01T00:00:00Z").is_err());

        let (dt, ms) = validate_datetime_rfc3339("2026-06-15T09:30:00+08:00").unwrap();
        assert_eq!(dt, "2026-06-15T09:30:00+08:00");
        let (_, ms_utc) = validate_datetime_rfc3339("2026-06-15T01:30:00Z").unwrap();
        assert_eq!(ms, ms_utc);

        assert_eq!(parse_duration_seconds(&json!("01:02:03")).unwrap(), 3723);
        assert_eq!(format_duration_hms(3723), "01:02:03");
        assert_eq!(parse_duration_seconds(&json!("1h30m")).unwrap(), 5400);
        assert!(parse_duration_seconds(&json!(-10)).is_err());

        let fchk = make_field("f_chk", "checkbox", json!({}));
        assert_eq!(
            validate_and_canonicalize_value(&fchk, &json!(true), None).unwrap(),
            Some(json!(true))
        );
        assert!(validate_and_canonicalize_value(&fchk, &json!("true"), None).is_err());
    }

    #[test]
    fn t064_sensitive_column_policy_enforces_all_channels() {
        let f = make_field(
            "fld_salary",
            "currency",
            json!({
                "sensitive_policy": {
                    "enabled": true,
                    "classification": "confidential",
                    "allow_view_roles": ["project_admin", "team_owner"],
                    "allow_edit_roles": ["team_owner"],
                    "allow_export_roles": ["team_owner"],
                    "allow_outbound": false,
                    "allow_model": false,
                    "allow_agent": false
                }
            }),
        );

        let editor_view = FieldAccessContext {
            subject_uid: "usr_editor".to_owned(),
            subject_kind: SubjectKind::Human,
            project_role: Some("editor".to_owned()),
            team_role: Some("member".to_owned()),
            channel: FieldAccessChannel::View,
        };
        assert!(!can_access_field(&f, &editor_view));

        let admin_view = FieldAccessContext {
            subject_uid: "usr_admin".to_owned(),
            subject_kind: SubjectKind::Human,
            project_role: Some("project_admin".to_owned()),
            team_role: Some("member".to_owned()),
            channel: FieldAccessChannel::View,
        };
        assert!(can_access_field(&f, &admin_view));

        let mut admin_edit = admin_view.clone();
        admin_edit.channel = FieldAccessChannel::Edit;
        assert!(!can_access_field(&f, &admin_edit));

        let mut owner_export = admin_view.clone();
        owner_export.team_role = Some("team_owner".to_owned());
        owner_export.channel = FieldAccessChannel::Export;
        assert!(can_access_field(&f, &owner_export));

        // Outbound still blocked because allow_outbound == false
        owner_export.channel = FieldAccessChannel::Outbound;
        assert!(!can_access_field(&f, &owner_export));

        // Model & Agent blocked
        let model_ctx = FieldAccessContext {
            subject_uid: "usr_owner".to_owned(),
            subject_kind: SubjectKind::Model,
            project_role: Some("project_admin".to_owned()),
            team_role: Some("team_owner".to_owned()),
            channel: FieldAccessChannel::Model,
        };
        assert!(!can_access_field(&f, &model_ctx));

        let agent_ctx = FieldAccessContext {
            subject_uid: "agt_1".to_owned(),
            subject_kind: SubjectKind::Agent,
            project_role: Some("editor".to_owned()),
            team_role: None,
            channel: FieldAccessChannel::Agent,
        };
        assert!(!can_access_field(&f, &agent_ctx));

        // Redaction omits raw value cleanly
        let mut rec = Map::new();
        rec.insert(
            "fld_salary".to_owned(),
            json!({"amount": "50000.00", "currency": "CNY"}),
        );
        rec.insert("fld_name".to_owned(), json!("Alice"));
        let redacted = redact_record_for_channel(&[f], &mut rec, &agent_ctx, RedactionMode::Omit);
        assert_eq!(redacted, vec!["fld_salary".to_owned()]);
        assert!(!rec.contains_key("fld_salary"));
        assert_eq!(rec.get("fld_name"), Some(&json!("Alice")));
    }

    #[test]
    fn t063_t064_db_auto_number_unique_and_dependencies() {
        let conn = setup_mem_db();
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_1', 'alice', 'alice', 'hash', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let uid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_1', 'Demo', ?1, 1000)",
            [uid],
        )
        .unwrap();
        let pid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_tables (table_uid, project_id, name, primary_field_uid, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('tbl_1', ?1, 'Assets', 'fld_name', 'usr_1', 'usr_1', 1000, 1000)",
            [pid],
        )
        .unwrap();
        let tid: i64 = conn.last_insert_rowid();

        // Auto-number monotonic uniqueness
        let n1 = allocate_auto_number_in_tx(&conn, tid, &json!({"prefix": "AST-", "pad_width": 4}))
            .unwrap();
        let n2 = allocate_auto_number_in_tx(&conn, tid, &json!({"prefix": "AST-", "pad_width": 4}))
            .unwrap();
        assert_eq!(n1, json!("AST-0001"));
        assert_eq!(n2, json!("AST-0002"));

        // Dependency registration + delete blocked until confirmed & replaced
        conn.execute(
            "INSERT INTO tbl_fields (field_uid, table_id, name, field_type, position, is_primary, created_at_ms, updated_at_ms)
             VALUES ('fld_name', ?1, 'Name', 'text', 0, 1, 1000, 1000),
                    ('fld_old', ?1, 'Old', 'text', 1, 0, 1000, 1000),
                    ('fld_new', ?1, 'New', 'text', 2, 0, 1000, 1000)",
            [tid],
        )
        .unwrap();
        register_field_dependency(
            &conn,
            tid,
            "fld_old",
            "formula",
            "fld_total",
            "Total Formula",
            &json!({}),
            1000,
        )
        .unwrap();

        // Unconfirmed delete rejected
        assert!(delete_field_in_tx(&conn, tid, "fld_old", false, None, "usr_1", 2000).is_err());
        // Confirmed delete without replacement blocked by dependency
        assert!(delete_field_in_tx(&conn, tid, "fld_old", true, None, "usr_1", 2000).is_err());
        // Confirmed delete with replacement succeeds and rebinds dependency
        let del = delete_field_in_tx(&conn, tid, "fld_old", true, Some("fld_new"), "usr_1", 2000)
            .unwrap();
        assert_eq!(del.rebound_dependency_count, 1);
        let rebound_deps = list_field_dependencies(&conn, tid, "fld_new").unwrap();
        assert_eq!(rebound_deps.len(), 1);
        assert_eq!(rebound_deps[0].consumer_uid, "fld_total");
    }

    #[test]
    fn t063_reference_redaction_never_leaks_deleted_title() {
        let conn = setup_mem_db();
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_1', 'alice', 'alice', 'hash', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let uid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_1', 'Demo', ?1, 1000)",
            [uid],
        )
        .unwrap();
        let pid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tasks (task_uid, project_id, title, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('tsk_secret', ?1, 'Top Secret Merger Plan', 'usr_1', 'usr_1', 1000, 1000)",
            [pid],
        )
        .unwrap();

        assert!(validate_authorized_reference(&conn, pid, "task", "tsk_secret").is_ok());
        let active = resolve_reference_for_read(&conn, pid, "task", "tsk_secret").unwrap();
        assert_eq!(active["stale"], json!(false));
        assert_eq!(active["label"], json!("Top Secret Merger Plan"));

        // Soft-delete task -> stale redaction MUST NOT leak title
        conn.execute(
            "UPDATE tasks SET deleted_at_ms = 2000 WHERE task_uid = 'tsk_secret'",
            [],
        )
        .unwrap();
        let stale = resolve_reference_for_read(&conn, pid, "task", "tsk_secret").unwrap();
        assert_eq!(stale, json!({ "ref_uid": "tsk_secret", "stale": true }));
        assert!(!stale.to_string().contains("Top Secret"));
    }

    #[test]
    fn t064_atomic_unique_index_rejects_duplicate_and_conversion_preserves_old() {
        let conn = setup_mem_db();
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_1', 'alice', 'alice', 'hash', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let uid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_1', 'Demo', ?1, 1000)",
            [uid],
        )
        .unwrap();
        let pid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_tables (table_uid, project_id, name, primary_field_uid, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('tbl_1', ?1, 'Inventory', 'fld_sku', 'usr_1', 'usr_1', 1000, 1000)",
            [pid],
        )
        .unwrap();
        let tid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_fields (field_uid, table_id, name, field_type, position, is_primary, is_unique, created_at_ms, updated_at_ms)
             VALUES ('fld_sku', ?1, 'SKU', 'text', 0, 1, 1, 1000, 1000)",
            [tid],
        )
        .unwrap();
        let fid: i64 = conn.last_insert_rowid();
        let mut f = make_field("fld_sku", "text", json!({}));
        f.is_primary = true;
        f.is_unique = true;

        conn.execute(
            "INSERT INTO tbl_records (record_uid, table_id, version, position, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_1', ?1, 1, 0, '{\"fld_sku\":\"00100\"}', 'usr_1', 'usr_1', 1000, 1000),
                    ('rec_2', ?1, 1, 1, '{\"fld_sku\":\"00100\"}', 'usr_1', 'usr_1', 1000, 1000)",
            [tid],
        )
        .unwrap();
        let r1: i64 = conn
            .query_row(
                "SELECT id FROM tbl_records WHERE record_uid = 'rec_1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let r2: i64 = conn
            .query_row(
                "SELECT id FROM tbl_records WHERE record_uid = 'rec_2'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        let mut fids = HashMap::new();
        fids.insert("fld_sku".to_owned(), fid);
        let mut v1 = Map::new();
        v1.insert("fld_sku".to_owned(), json!("00100"));
        sync_record_typed_indexes_v2(&conn, tid, r1, std::slice::from_ref(&f), &fids, &v1).unwrap();
        let dup =
            sync_record_typed_indexes_v2(&conn, tid, r2, std::slice::from_ref(&f), &fids, &v1);
        assert!(matches!(dup, Err(TableError::Conflict(_))));

        // Conversion preview detects leading-zero loss & failure, and AbortOnFailure preserves old values
        conn.execute(
            "UPDATE tbl_records SET values_json = '{\"fld_sku\":\"not-a-num\"}' WHERE record_uid = 'rec_2'",
            [],
        )
        .unwrap();
        let preview = preview_field_type_conversion(&conn, tid, &f, "integer", None).unwrap();
        assert_eq!(preview.lossy_count, 1);
        assert_eq!(preview.failed_count, 1);

        let err = commit_field_type_conversion_in_tx(
            &conn,
            tid,
            &f,
            "integer",
            None,
            ConversionFailureMode::AbortOnFailure,
            "usr_1",
            2000,
        );
        assert!(err.is_err());
        let preserved: String = conn
            .query_row(
                "SELECT values_json FROM tbl_records WHERE record_uid = 'rec_2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(preserved.contains("not-a-num"));
    }
}
