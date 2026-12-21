#![allow(
    clippy::too_many_arguments,
    clippy::should_implement_trait,
    clippy::type_complexity
)]

//! Restricted Field Formula Engine, Function Library, and Incremental Recalculation
//! (T077, T078, T079; PRD §07.2, §07.4 & §3.2).
//!
//! Security & determinism guarantees:
//! - **Zero arbitrary code execution**: hand-written tokenizer + recursive-descent AST parser
//!   with hard bounds (`MAX_TOKENS = 1024`, `MAX_AST_DEPTH = 32`, `MAX_EVAL_STEPS = 4096`).
//! - **Rename resilience**: field references are canonicalized to stable `{fld_xxx}` UIDs in AST
//!   and persisted in `tbl_formula_defs.expression_canonical`, so renaming a field never breaks formulas.
//! - **Cycle detection**: full DFS path reporting (`A -> B -> C -> A`) across same-table and cross-table
//!   dependencies (`tbl_formula_deps`), refusing cyclic configurations before save.
//! - **Exact decimal currency math**: `Decimal128` (`i128` scaled fixed-point) eliminates float drift
//!   and rejects cross-currency arithmetic without an explicit FX rate.
//! - **Strict value domain**: `Null`, `0`, `""`, `Error`, and `Redacted` are strictly distinct.
//!   Errors never coerce to `0`. `Redacted` (from sensitive columns) is taint-propagated through
//!   ALL functions including `IF`, `IFERROR`, and `ISBLANK` so derived formulas can never act as
//!   an inference oracle for restricted sensitive columns.
//! - **Monotonic `recalc_seq` (T079)**: out-of-order recalculation results with older sequence numbers
//!   are rejected; failures preserve `last_valid_value_json` + `last_valid_at_ms` + `status='error'`
//!   and recover cleanly once inputs are fixed.

use crate::db::{DbError, DbPool};
use crate::scope_guard::{Channel, FieldPolicy, OperationMode};
use crate::table_fields::{
    hydrate_record_values_for_read, register_field_dependency, unregister_consumer_dependencies,
};
use crate::table_relations::{
    DerivedFieldResult, LookupConfig, ViewerFieldContext, evaluate_lookup_tx,
    is_field_config_sensitive, is_field_readable_by_viewer, populate_derived_relation_fields_in_tx,
};
use crate::tables::{ComputedCellMetaDto, FieldDef, RecordItem, TableError, load_fields_for_table};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime};

pub const MAX_TOKENS: usize = 1024;
pub const MAX_AST_DEPTH: usize = 32;
pub const MAX_EVAL_STEPS: usize = 4096;

// ============================================================================
// Exact Fixed-Point Decimal (i128 scaled, zero float drift)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decimal128 {
    pub mantissa: i128,
    pub scale: u8,
}

impl Decimal128 {
    pub const MAX_SCALE: u8 = 12;

    pub fn from_i64(v: i64) -> Self {
        Self {
            mantissa: i128::from(v),
            scale: 0,
        }
    }

    pub fn zero() -> Self {
        Self {
            mantissa: 0,
            scale: 0,
        }
    }

    pub fn is_zero(self) -> bool {
        self.mantissa == 0
    }

    pub fn is_negative(self) -> bool {
        self.mantissa < 0
    }

    pub fn abs(self) -> Option<Self> {
        Some(Self {
            mantissa: self.mantissa.checked_abs()?,
            scale: self.scale,
        })
    }

    pub fn neg(self) -> Option<Self> {
        Some(Self {
            mantissa: self.mantissa.checked_neg()?,
            scale: self.scale,
        })
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        let (neg, body) = if let Some(rest) = s.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = s.strip_prefix('+') {
            (false, rest)
        } else {
            (false, s)
        };
        if body.is_empty() {
            return None;
        }
        let mut parts = body.split('.');
        let int_part = parts.next()?;
        let frac_part = parts.next();
        if parts.next().is_some() {
            return None;
        }
        let frac = frac_part.unwrap_or("");
        if int_part.is_empty() && frac.is_empty() {
            return None;
        }
        if !int_part.chars().all(|c| c.is_ascii_digit())
            || !frac.chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        if frac.len() > Self::MAX_SCALE as usize {
            return None;
        }
        let mut digits = String::with_capacity(int_part.len() + frac.len());
        digits.push_str(int_part);
        digits.push_str(frac);
        let mag: i128 = digits.parse().ok()?;
        let mantissa = if neg { mag.checked_neg()? } else { mag };
        Some(Self {
            mantissa,
            scale: frac.len() as u8,
        })
    }

    fn pow10(exp: u8) -> Option<i128> {
        10_i128.checked_pow(u32::from(exp))
    }

    pub fn rescale_half_up(self, target_scale: u8) -> Option<Self> {
        if self.scale == target_scale {
            return Some(self);
        }
        if target_scale > self.scale {
            let diff = target_scale - self.scale;
            if diff > Self::MAX_SCALE {
                return None;
            }
            let factor = Self::pow10(diff)?;
            Some(Self {
                mantissa: self.mantissa.checked_mul(factor)?,
                scale: target_scale,
            })
        } else {
            let factor = Self::pow10(self.scale - target_scale)?;
            let q = self.mantissa / factor;
            let r = (self.mantissa % factor).abs();
            let rounded = if r * 2 >= factor {
                if self.mantissa >= 0 { q + 1 } else { q - 1 }
            } else {
                q
            };
            Some(Self {
                mantissa: rounded,
                scale: target_scale,
            })
        }
    }

    pub fn round_away_from_zero(self, digits: i64) -> Option<Self> {
        self.round_with_mode(digits, RoundMode::AwayFromZero)
    }

    pub fn round_toward_zero(self, digits: i64) -> Option<Self> {
        self.round_with_mode(digits, RoundMode::TowardZero)
    }

    pub fn round_half_up(self, digits: i64) -> Option<Self> {
        self.round_with_mode(digits, RoundMode::HalfUp)
    }

    pub fn floor_int(self) -> Option<Self> {
        if self.scale == 0 {
            return Some(self);
        }
        let factor = Self::pow10(self.scale)?;
        let q = self.mantissa / factor;
        let r = self.mantissa % factor;
        let res = if r < 0 { q - 1 } else { q };
        Some(Self {
            mantissa: res,
            scale: 0,
        })
    }

    pub fn ceil_int(self) -> Option<Self> {
        if self.scale == 0 {
            return Some(self);
        }
        let factor = Self::pow10(self.scale)?;
        let q = self.mantissa / factor;
        let r = self.mantissa % factor;
        let res = if r > 0 { q + 1 } else { q };
        Some(Self {
            mantissa: res,
            scale: 0,
        })
    }

    fn round_with_mode(self, digits: i64, mode: RoundMode) -> Option<Self> {
        if digits >= 0 {
            let target = (digits as u8).min(Self::MAX_SCALE);
            if target >= self.scale {
                return self.rescale_half_up(target);
            }
            let factor = Self::pow10(self.scale - target)?;
            let q = self.mantissa / factor;
            let r = self.mantissa % factor;
            let rounded = match mode {
                RoundMode::HalfUp => {
                    if r.abs() * 2 >= factor {
                        if self.mantissa >= 0 { q + 1 } else { q - 1 }
                    } else {
                        q
                    }
                }
                RoundMode::AwayFromZero => {
                    if r != 0 {
                        if self.mantissa >= 0 { q + 1 } else { q - 1 }
                    } else {
                        q
                    }
                }
                RoundMode::TowardZero => q,
            };
            Some(Self {
                mantissa: rounded,
                scale: target,
            })
        } else {
            // Round to tens/hundreds/etc. without double-rounding.
            let neg_digits = digits.unsigned_abs().min(12) as u8;
            let total_shift = u32::from(self.scale) + u32::from(neg_digits);
            let factor = 10_i128.checked_pow(total_shift)?;
            let out_factor = Self::pow10(neg_digits)?;
            let q = self.mantissa / factor;
            let r = self.mantissa % factor;
            let rounded = match mode {
                RoundMode::HalfUp => {
                    if r.abs().checked_mul(2)? >= factor {
                        if self.mantissa >= 0 { q + 1 } else { q - 1 }
                    } else {
                        q
                    }
                }
                RoundMode::AwayFromZero => {
                    if r != 0 {
                        if self.mantissa >= 0 { q + 1 } else { q - 1 }
                    } else {
                        q
                    }
                }
                RoundMode::TowardZero => q,
            };
            Some(Self {
                mantissa: rounded.checked_mul(out_factor)?,
                scale: 0,
            })
        }
    }

    pub fn add(self, other: Self) -> Option<Self> {
        let s = self.scale.max(other.scale);
        let a = self.rescale_half_up(s)?;
        let b = other.rescale_half_up(s)?;
        Some(Self {
            mantissa: a.mantissa.checked_add(b.mantissa)?,
            scale: s,
        })
    }

    pub fn sub(self, other: Self) -> Option<Self> {
        let s = self.scale.max(other.scale);
        let a = self.rescale_half_up(s)?;
        let b = other.rescale_half_up(s)?;
        Some(Self {
            mantissa: a.mantissa.checked_sub(b.mantissa)?,
            scale: s,
        })
    }

    pub fn mul(self, other: Self) -> Option<Self> {
        let raw_m = self.mantissa.checked_mul(other.mantissa)?;
        let raw_s = self.scale.saturating_add(other.scale);
        let raw = Self {
            mantissa: raw_m,
            scale: raw_s,
        };
        if raw_s > Self::MAX_SCALE {
            raw.rescale_half_up(Self::MAX_SCALE)
        } else {
            Some(raw.normalize())
        }
    }

    pub fn div(self, other: Self, target_scale: u8) -> Option<Self> {
        if other.mantissa == 0 {
            return None;
        }
        let work_scale = target_scale.min(Self::MAX_SCALE - 1).saturating_add(1);
        let exp_diff = i32::from(work_scale) + i32::from(other.scale) - i32::from(self.scale);
        let q = if exp_diff >= 0 {
            if exp_diff > 24 {
                return None;
            }
            let factor = 10_i128.checked_pow(exp_diff as u32)?;
            let scaled_num = self.mantissa.checked_mul(factor)?;
            scaled_num / other.mantissa
        } else {
            let neg_diff = -exp_diff;
            if neg_diff > 24 {
                return None;
            }
            let factor = 10_i128.checked_pow(neg_diff as u32)?;
            let scaled_den = other.mantissa.checked_mul(factor)?;
            self.mantissa / scaled_den
        };
        Self {
            mantissa: q,
            scale: work_scale,
        }
        .rescale_half_up(target_scale)
        .map(Self::normalize)
    }

    pub fn rem(self, other: Self) -> Option<Self> {
        if other.mantissa == 0 {
            return None;
        }
        let s = self.scale.max(other.scale);
        let a = self.rescale_half_up(s)?;
        let b = other.rescale_half_up(s)?;
        Some(
            Self {
                mantissa: a.mantissa % b.mantissa,
                scale: s,
            }
            .normalize(),
        )
    }

    pub fn pow_int(self, exp: i32) -> Option<Self> {
        if exp == 0 {
            return Some(Self::from_i64(1));
        }
        if exp < 0 {
            let pos = self.pow_int(exp.checked_neg()?)?;
            return Self::from_i64(1).div(pos, 8);
        }
        if exp > 30 {
            return None;
        }
        let mut acc = Self::from_i64(1);
        for _ in 0..exp {
            acc = acc.mul(self)?;
        }
        Some(acc)
    }

    pub fn normalize(mut self) -> Self {
        if self.mantissa == 0 {
            self.scale = 0;
            return self;
        }
        while self.scale > 0 && self.mantissa % 10 == 0 {
            self.mantissa /= 10;
            self.scale -= 1;
        }
        self
    }

    pub fn cmp_exact(self, other: Self) -> std::cmp::Ordering {
        let a_norm = self.normalize();
        let b_norm = other.normalize();
        let s = a_norm.scale.max(b_norm.scale);
        let a = a_norm.rescale_half_up(s).map(|v| v.mantissa).unwrap_or(0);
        let b = b_norm.rescale_half_up(s).map(|v| v.mantissa).unwrap_or(0);
        a.cmp(&b)
    }

    pub fn to_i64_trunc(self) -> Option<i64> {
        let factor = Self::pow10(self.scale)?;
        i64::try_from(self.mantissa / factor).ok()
    }

    pub fn format_fixed(self, scale: u8) -> String {
        let s_val = self.rescale_half_up(scale).unwrap_or(self);
        if s_val.scale == 0 {
            return s_val.mantissa.to_string();
        }
        let neg = s_val.mantissa < 0;
        let abs = s_val.mantissa.unsigned_abs();
        let factor = 10_u128.pow(u32::from(s_val.scale));
        let int_part = abs / factor;
        let frac_part = abs % factor;
        let width = s_val.scale as usize;
        if neg {
            format!("-{int_part}.{frac_part:0width$}")
        } else {
            format!("{int_part}.{frac_part:0width$}")
        }
    }

    pub fn format_canonical(self) -> String {
        let n = self.normalize();
        n.format_fixed(n.scale)
    }
}

#[derive(Debug, Clone, Copy)]
enum RoundMode {
    HalfUp,
    AwayFromZero,
    TowardZero,
}

// ============================================================================
// T077: Bilingual Function Catalog (`zh-CN` & `en`)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FunctionCategory {
    Arithmetic,
    Logic,
    Conditional,
    Text,
    Date,
    Rounding,
    Null,
    Relation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCatalogEntry {
    pub name: &'static str,
    pub category: FunctionCategory,
    pub signature: &'static str,
    pub min_args: usize,
    pub max_args: Option<usize>,
    pub return_type: StaticType,
    pub summary_zh: &'static str,
    pub summary_en: &'static str,
    pub example: &'static str,
    pub example_formula: &'static str,
    pub example_result_zh: &'static str,
    pub example_result_en: &'static str,
}

/// Alias matching REST API documentation (`FunctionDoc`).
pub type FunctionDoc = FunctionCatalogEntry;

fn cat_entry(
    name: &'static str,
    category: FunctionCategory,
    signature: &'static str,
    min_args: usize,
    max_args: Option<usize>,
    return_type: StaticType,
    summary_zh: &'static str,
    summary_en: &'static str,
    example_formula: &'static str,
    example_result_zh: &'static str,
    example_result_en: &'static str,
) -> FunctionCatalogEntry {
    FunctionCatalogEntry {
        name,
        category,
        signature,
        min_args,
        max_args,
        return_type,
        summary_zh,
        summary_en,
        example: example_formula,
        example_formula,
        example_result_zh,
        example_result_en,
    }
}

pub fn function_catalog() -> Vec<FunctionCatalogEntry> {
    use FunctionCategory as FC;
    use StaticType as ST;
    vec![
        // Arithmetic
        cat_entry(
            "SUM",
            FC::Arithmetic,
            "SUM(val1, val2, ...)",
            1,
            None,
            ST::Number,
            "计算多个数值或同币种金额之和（忽略空值）",
            "Sum multiple numbers or same-currency amounts (ignoring nulls)",
            "SUM({单价}, 10)",
            "40",
            "40",
        ),
        cat_entry(
            "ABS",
            FC::Arithmetic,
            "ABS(number)",
            1,
            Some(1),
            ST::Number,
            "返回数值或金额的绝对值",
            "Return the absolute value of a number or currency",
            "ABS(-12.5)",
            "12.5",
            "12.5",
        ),
        cat_entry(
            "MOD",
            FC::Arithmetic,
            "MOD(dividend, divisor)",
            2,
            Some(2),
            ST::Number,
            "返回两数相除的余数",
            "Return remainder of division",
            "MOD(10, 3)",
            "1",
            "1",
        ),
        cat_entry(
            "POW",
            FC::Arithmetic,
            "POW(base, exponent)",
            2,
            Some(2),
            ST::Number,
            "返回底数的整数次幂",
            "Raise base to an integer power",
            "POW(2, 3)",
            "8",
            "8",
        ),
        // Logic
        cat_entry(
            "AND",
            FC::Logic,
            "AND(cond1, cond2, ...)",
            1,
            None,
            ST::Bool,
            "所有条件均为真时返回 TRUE",
            "Return TRUE when all conditions are true",
            "AND({数量} > 0, {状态} == \"启用\")",
            "TRUE",
            "TRUE",
        ),
        cat_entry(
            "OR",
            FC::Logic,
            "OR(cond1, cond2, ...)",
            1,
            None,
            ST::Bool,
            "任一条件为真时返回 TRUE",
            "Return TRUE when any condition is true",
            "OR({优先级} == \"高\", {逾期})",
            "TRUE",
            "TRUE",
        ),
        cat_entry(
            "NOT",
            FC::Logic,
            "NOT(cond)",
            1,
            Some(1),
            ST::Bool,
            "对布尔值取反",
            "Invert a boolean value",
            "NOT({已归档})",
            "TRUE",
            "TRUE",
        ),
        // Conditional
        cat_entry(
            "IF",
            FC::Conditional,
            "IF(condition, then_val, else_val)",
            3,
            Some(3),
            ST::Any,
            "按条件分支返回结果（惰性求值，避免未选分支报错）",
            "Return one value if condition is true, otherwise another (short-circuit)",
            "IF({月费} > 100, \"高\", \"低\")",
            "低",
            "Low",
        ),
        cat_entry(
            "SWITCH",
            FC::Conditional,
            "SWITCH(expr, case1, val1, ..., [default])",
            3,
            None,
            ST::Any,
            "按表达式匹配多个分支，可选默认返回值",
            "Match an expression against multiple cases with optional default",
            "SWITCH({周期}, \"月\", 1, \"年\", 12, 0)",
            "12",
            "12",
        ),
        cat_entry(
            "COALESCE",
            FC::Conditional,
            "COALESCE(val1, val2, ...)",
            1,
            None,
            ST::Any,
            "返回第一个非空（非 Null）参数",
            "Return the first non-null argument",
            "COALESCE({别名}, {名称}, \"未命名\")",
            "主服务器",
            "Primary Server",
        ),
        cat_entry(
            "IFERROR",
            FC::Conditional,
            "IFERROR(expr, fallback)",
            2,
            Some(2),
            ST::Any,
            "当表达式产生错误时返回兜底值（不掩盖敏感权限拦截）",
            "Return fallback value when expression evaluates to an error (never bypasses sensitive redaction)",
            "IFERROR({总额} / {数量}, 0)",
            "0",
            "0",
        ),
        // Text
        cat_entry(
            "CONCAT",
            FC::Text,
            "CONCAT(val1, val2, ...)",
            1,
            None,
            ST::Text,
            "将多个值拼接为文本（空值视为空串）",
            "Concatenate values into text (null treated as empty string)",
            "CONCAT({供应商}, \" - \", {资产名})",
            "Alpha - VPS-1",
            "Alpha - VPS-1",
        ),
        cat_entry(
            "LEN",
            FC::Text,
            "LEN(text)",
            1,
            Some(1),
            ST::Number,
            "返回文本的字符数（按 Unicode 字符计数）",
            "Return character length of text (Unicode scalar count)",
            "LEN(\"服务器A\")",
            "4",
            "4",
        ),
        cat_entry(
            "LEFT",
            FC::Text,
            "LEFT(text, count)",
            2,
            Some(2),
            ST::Text,
            "从左侧截取指定数量字符",
            "Extract leftmost N characters",
            "LEFT(\"NOOKREL\", 4)",
            "NOOK",
            "NOOK",
        ),
        cat_entry(
            "RIGHT",
            FC::Text,
            "RIGHT(text, count)",
            2,
            Some(2),
            ST::Text,
            "从右侧截取指定数量字符",
            "Extract rightmost N characters",
            "RIGHT(\"NOOKREL\", 3)",
            "REL",
            "REL",
        ),
        cat_entry(
            "MID",
            FC::Text,
            "MID(text, start_1based, count)",
            3,
            Some(3),
            ST::Text,
            "从 1 起始位置截取指定长度子串",
            "Extract substring starting at 1-based index",
            "MID(\"NOOKREL\", 2, 3)",
            "OOK",
            "OOK",
        ),
        cat_entry(
            "UPPER",
            FC::Text,
            "UPPER(text)",
            1,
            Some(1),
            ST::Text,
            "转换为大写字母",
            "Convert text to uppercase",
            "UPPER(\"usd\")",
            "USD",
            "USD",
        ),
        cat_entry(
            "LOWER",
            FC::Text,
            "LOWER(text)",
            1,
            Some(1),
            ST::Text,
            "转换为小写字母",
            "Convert text to lowercase",
            "LOWER(\"USD\")",
            "usd",
            "usd",
        ),
        cat_entry(
            "TRIM",
            FC::Text,
            "TRIM(text)",
            1,
            Some(1),
            ST::Text,
            "去除首尾空白字符",
            "Remove leading and trailing whitespace",
            "TRIM(\"  abc  \")",
            "abc",
            "abc",
        ),
        cat_entry(
            "CONTAINS",
            FC::Text,
            "CONTAINS(text, substring)",
            2,
            Some(2),
            ST::Bool,
            "判断文本是否包含指定子串",
            "Check whether text contains substring",
            "CONTAINS({主机名}, \"prod\")",
            "TRUE",
            "TRUE",
        ),
        cat_entry(
            "REPLACE",
            FC::Text,
            "REPLACE(text, old, new)",
            3,
            Some(3),
            ST::Text,
            "将文本中的指定子串替换为新文本",
            "Replace all occurrences of old substring with new",
            "REPLACE(\"a-b-c\", \"-\", \"_\")",
            "a_b_c",
            "a_b_c",
        ),
        // Date
        cat_entry(
            "TODAY",
            FC::Date,
            "TODAY()",
            0,
            Some(0),
            ST::Date,
            "返回当前日期（纯日期，无时区漂移）",
            "Return current calendar date",
            "TODAY()",
            "2026-12-14",
            "2026-12-14",
        ),
        cat_entry(
            "NOW",
            FC::Date,
            "NOW()",
            0,
            Some(0),
            ST::DateTime,
            "返回当前 UTC 时刻",
            "Return current UTC timestamp",
            "NOW()",
            "2026-12-14T08:00:00Z",
            "2026-12-14T08:00:00Z",
        ),
        cat_entry(
            "YEAR",
            FC::Date,
            "YEAR(date)",
            1,
            Some(1),
            ST::Number,
            "提取日期的年份",
            "Extract year from a date",
            "YEAR({到期日})",
            "2026",
            "2026",
        ),
        cat_entry(
            "MONTH",
            FC::Date,
            "MONTH(date)",
            1,
            Some(1),
            ST::Number,
            "提取日期的月份（1-12）",
            "Extract month (1-12) from a date",
            "MONTH({到期日})",
            "12",
            "12",
        ),
        cat_entry(
            "DAY",
            FC::Date,
            "DAY(date)",
            1,
            Some(1),
            ST::Number,
            "提取日期的日（1-31）",
            "Extract day of month (1-31)",
            "DAY({到期日})",
            "14",
            "14",
        ),
        cat_entry(
            "DATE_ADD",
            FC::Date,
            "DATE_ADD(date, amount, unit)",
            3,
            Some(3),
            ST::Date,
            "日期加减（unit 支持 day/week/month/year）",
            "Add interval to date (unit: day/week/month/year)",
            "DATE_ADD({到期日}, 7, \"day\")",
            "2026-12-21",
            "2026-12-21",
        ),
        cat_entry(
            "DATE_DIFF",
            FC::Date,
            "DATE_DIFF(end_date, start_date, unit)",
            3,
            Some(3),
            ST::Number,
            "计算两个日期之差（unit 支持 day/week/month/year）",
            "Compute difference between two dates (end - start)",
            "DATE_DIFF({到期日}, TODAY(), \"day\")",
            "7",
            "7",
        ),
        cat_entry(
            "FORMAT_DATE",
            FC::Date,
            "FORMAT_DATE(date, pattern)",
            2,
            Some(2),
            ST::Text,
            "按格式模板格式化日期（支持 YYYY/MM/DD）",
            "Format date with pattern (YYYY, MM, DD)",
            "FORMAT_DATE({到期日}, \"YYYY-MM\")",
            "2026-12",
            "2026-12",
        ),
        // Rounding
        cat_entry(
            "ROUND",
            FC::Rounding,
            "ROUND(number, digits)",
            2,
            Some(2),
            ST::Number,
            "按指定小数位四舍五入",
            "Round number to specified decimal digits (half-up)",
            "ROUND(3.145, 2)",
            "3.15",
            "3.15",
        ),
        cat_entry(
            "ROUNDUP",
            FC::Rounding,
            "ROUNDUP(number, digits)",
            2,
            Some(2),
            ST::Number,
            "远离零方向向上舍入",
            "Round away from zero to specified digits",
            "ROUNDUP(3.141, 2)",
            "3.15",
            "3.15",
        ),
        cat_entry(
            "ROUNDDOWN",
            FC::Rounding,
            "ROUNDDOWN(number, digits)",
            2,
            Some(2),
            ST::Number,
            "向零方向截断舍入",
            "Round toward zero to specified digits",
            "ROUNDDOWN(3.149, 2)",
            "3.14",
            "3.14",
        ),
        cat_entry(
            "FLOOR",
            FC::Rounding,
            "FLOOR(number)",
            1,
            Some(1),
            ST::Number,
            "向下取整至不大于该数的最大整数",
            "Largest integer less than or equal to number",
            "FLOOR(-2.1)",
            "-3",
            "-3",
        ),
        cat_entry(
            "CEIL",
            FC::Rounding,
            "CEIL(number)",
            1,
            Some(1),
            ST::Number,
            "向上取整至不小于该数的最小整数",
            "Smallest integer greater than or equal to number",
            "CEIL(2.1)",
            "3",
            "3",
        ),
        // Null helpers
        cat_entry(
            "ISBLANK",
            FC::Null,
            "ISBLANK(val)",
            1,
            Some(1),
            ST::Bool,
            "仅当值为空值（Null）时返回 TRUE；0 与空字符串返回 FALSE",
            "Return TRUE only for Null; 0 and empty string return FALSE",
            "ISBLANK({备注})",
            "TRUE",
            "TRUE",
        ),
        cat_entry(
            "BLANK",
            FC::Null,
            "BLANK()",
            0,
            Some(0),
            ST::Null,
            "返回明确的空值（Null）",
            "Return explicit Null value",
            "IF({隐藏}, BLANK(), {名称})",
            "Null",
            "Null",
        ),
        // Relation helpers
        cat_entry(
            "REL_COUNT",
            FC::Relation,
            "REL_COUNT({relation_field})",
            1,
            Some(1),
            ST::Number,
            "统计关联字段的有效关联记录数",
            "Count active linked records on a relation field",
            "REL_COUNT({资产})",
            "2",
            "2",
        ),
        cat_entry(
            "REL_SUM",
            FC::Relation,
            "REL_SUM({relation_field}, \"target_field_uid\")",
            2,
            Some(2),
            ST::Number,
            "汇总关联记录指定数值或同币种金额字段之和",
            "Sum target numeric/currency field across linked records",
            "REL_SUM({资产}, \"fld_cost\")",
            "80.00 USD",
            "80.00 USD",
        ),
        cat_entry(
            "REL_AVG",
            FC::Relation,
            "REL_AVG({relation_field}, \"target_field_uid\")",
            2,
            Some(2),
            ST::Number,
            "计算关联记录指定字段的平均值",
            "Average target field across linked records",
            "REL_AVG({资产}, \"fld_cost\")",
            "40.00 USD",
            "40.00 USD",
        ),
        cat_entry(
            "REL_MIN",
            FC::Relation,
            "REL_MIN({relation_field}, \"target_field_uid\")",
            2,
            Some(2),
            ST::Any,
            "求关联记录指定字段的最小值",
            "Minimum target field value across linked records",
            "REL_MIN({资产}, \"fld_cost\")",
            "30.00 USD",
            "30.00 USD",
        ),
        cat_entry(
            "REL_MAX",
            FC::Relation,
            "REL_MAX({relation_field}, \"target_field_uid\")",
            2,
            Some(2),
            ST::Any,
            "求关联记录指定字段的最大值",
            "Maximum target field value across linked records",
            "REL_MAX({资产}, \"fld_cost\")",
            "50.00 USD",
            "50.00 USD",
        ),
        cat_entry(
            "LOOKUP",
            FC::Relation,
            "LOOKUP({relation_field}, \"target_field_uid\")",
            2,
            Some(2),
            ST::List,
            "通过关联字段读取目标记录的指定字段值列表",
            "Look up target field values across linked records",
            "LOOKUP({供应商}, \"fld_sup_name\")",
            "[\"Alpha Cloud\"]",
            "[\"Alpha Cloud\"]",
        ),
    ]
}

// ============================================================================
// T077: Span, Tokenizer, Restricted AST, Static Type Checker & Cycle Detector
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaDiagnostic {
    pub code: String,
    pub message_zh: String,
    pub message_en: String,
    pub span: Option<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaticType {
    Number,
    Currency,
    Text,
    Bool,
    Date,
    #[serde(rename = "datetime")]
    DateTime,
    List,
    Null,
    Relation,
    Any,
}

impl StaticType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Currency => "currency",
            Self::Text => "text",
            Self::Bool => "bool",
            Self::Date => "date",
            Self::DateTime => "datetime",
            Self::List => "list",
            Self::Null => "null",
            Self::Relation => "relation",
            Self::Any => "any",
        }
    }

    pub fn from_field_type(ft: &str) -> Self {
        match ft {
            "integer" | "decimal" | "percent" | "duration" | "auto_number" => Self::Number,
            "currency" => Self::Currency,
            "text" | "url" | "email" | "phone" | "status" | "single_select" => Self::Text,
            "checkbox" => Self::Bool,
            "date" => Self::Date,
            "datetime" | "created_at" | "updated_at" => Self::DateTime,
            "multi_select" | "lookup" => Self::List,
            "relation" => Self::Relation,
            _ => Self::Any,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
pub enum Expr {
    Null {
        span: Span,
    },
    Bool {
        value: bool,
        span: Span,
    },
    Number {
        raw: String,
        span: Span,
    },
    Text {
        value: String,
        span: Span,
    },
    /// Always canonicalized to stable `field_uid` so field rename NEVER breaks the AST!
    FieldRef {
        field_uid: String,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    Call {
        name: String,
        args: Vec<Expr>,
        span: Span,
    },
}

#[derive(Debug, Clone)]
enum TokenKind {
    Number(String),
    Text(String),
    Ident(String),
    FieldRef(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    AndAnd,
    OrOr,
    Bang,
    LParen,
    RParen,
    Comma,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    span: Span,
}

fn tokenize(input: &str) -> Result<Vec<Token>, FormulaDiagnostic> {
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens = Vec::new();

    while i < chars.len() {
        let (byte_idx, ch) = chars[i];
        if ch.is_whitespace() {
            if ch == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
            i += 1;
            continue;
        }
        if tokens.len() >= MAX_TOKENS {
            return Err(FormulaDiagnostic {
                code: "formula.too_many_tokens".to_owned(),
                message_zh: "公式过长，超出允许的词法单元上限".to_owned(),
                message_en: "Formula exceeds maximum allowed token count".to_owned(),
                span: Some(Span {
                    start: byte_idx,
                    end: byte_idx + ch.len_utf8(),
                    line,
                    col,
                }),
            });
        }

        let start_col = col;

        // Field reference `{fld_xxx}` or `{Field Name}`
        if ch == '{' {
            i += 1;
            col += 1;
            let mut inner = String::new();
            let mut closed = false;
            let mut end_byte = byte_idx + 1;
            while i < chars.len() {
                let (bi, c) = chars[i];
                if c == '}' {
                    end_byte = bi + 1;
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == '\n' {
                    break;
                }
                inner.push(c);
                i += 1;
                col += 1;
            }
            if !closed || inner.trim().is_empty() {
                return Err(FormulaDiagnostic {
                    code: "formula.unclosed_field_ref".to_owned(),
                    message_zh: "字段引用缺少闭合花括号或名称为空".to_owned(),
                    message_en: "Unclosed or empty field reference `{...}`".to_owned(),
                    span: Some(Span {
                        start: byte_idx,
                        end: end_byte,
                        line,
                        col: start_col,
                    }),
                });
            }
            tokens.push(Token {
                kind: TokenKind::FieldRef(inner.trim().to_owned()),
                span: Span {
                    start: byte_idx,
                    end: end_byte,
                    line,
                    col: start_col,
                },
            });
            continue;
        }

        // String literal `"..."` or `'...'`
        if ch == '"' || ch == '\'' {
            let quote = ch;
            i += 1;
            col += 1;
            let mut val = String::new();
            let mut closed = false;
            let mut end_byte = byte_idx + 1;
            while i < chars.len() {
                let (bi, c) = chars[i];
                if c == '\\' && i + 1 < chars.len() {
                    i += 1;
                    col += 1;
                    let (_, esc) = chars[i];
                    match esc {
                        'n' => val.push('\n'),
                        't' => val.push('\t'),
                        '\\' => val.push('\\'),
                        '"' => val.push('"'),
                        '\'' => val.push('\''),
                        other => val.push(other),
                    }
                    i += 1;
                    col += 1;
                    continue;
                }
                if c == quote {
                    end_byte = bi + c.len_utf8();
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                val.push(c);
                if c == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(FormulaDiagnostic {
                    code: "formula.unterminated_string".to_owned(),
                    message_zh: "字符串字面量缺少闭合引号".to_owned(),
                    message_en: "Unterminated string literal".to_owned(),
                    span: Some(Span {
                        start: byte_idx,
                        end: input.len(),
                        line,
                        col: start_col,
                    }),
                });
            }
            tokens.push(Token {
                kind: TokenKind::Text(val),
                span: Span {
                    start: byte_idx,
                    end: end_byte,
                    line,
                    col: start_col,
                },
            });
            continue;
        }

        // Number literal
        if ch.is_ascii_digit() {
            let mut raw = String::new();
            let mut has_dot = false;
            let mut end_byte = byte_idx;
            while i < chars.len() {
                let (bi, c) = chars[i];
                if c.is_ascii_digit() {
                    raw.push(c);
                    end_byte = bi + 1;
                    i += 1;
                    col += 1;
                } else if c == '.' && !has_dot {
                    has_dot = true;
                    raw.push(c);
                    end_byte = bi + 1;
                    i += 1;
                    col += 1;
                } else {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::Number(raw),
                span: Span {
                    start: byte_idx,
                    end: end_byte,
                    line,
                    col: start_col,
                },
            });
            continue;
        }

        // Identifier / keyword / function name
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut ident = String::new();
            let mut end_byte = byte_idx;
            while i < chars.len() {
                let (bi, c) = chars[i];
                if c.is_ascii_alphanumeric() || c == '_' {
                    ident.push(c);
                    end_byte = bi + 1;
                    i += 1;
                    col += 1;
                } else {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::Ident(ident),
                span: Span {
                    start: byte_idx,
                    end: end_byte,
                    line,
                    col: start_col,
                },
            });
            continue;
        }

        // Two-character and one-character operators
        let next_ch = chars.get(i + 1).map(|(_, c)| *c);
        let (kind, consumed) = match (ch, next_ch) {
            ('=', Some('=')) => (TokenKind::EqEq, 2),
            ('=', _) => (TokenKind::EqEq, 1),
            ('!', Some('=')) => (TokenKind::Neq, 2),
            ('<', Some('>')) => (TokenKind::Neq, 2),
            ('<', Some('=')) => (TokenKind::Lte, 2),
            ('>', Some('=')) => (TokenKind::Gte, 2),
            ('&', Some('&')) => (TokenKind::AndAnd, 2),
            ('|', Some('|')) => (TokenKind::OrOr, 2),
            ('+', _) => (TokenKind::Plus, 1),
            ('-', _) => (TokenKind::Minus, 1),
            ('*', _) => (TokenKind::Star, 1),
            ('/', _) => (TokenKind::Slash, 1),
            ('%', _) => (TokenKind::Percent, 1),
            ('<', _) => (TokenKind::Lt, 1),
            ('>', _) => (TokenKind::Gt, 1),
            ('!', _) => (TokenKind::Bang, 1),
            ('(', _) => (TokenKind::LParen, 1),
            (')', _) => (TokenKind::RParen, 1),
            (',', _) => (TokenKind::Comma, 1),
            _ => {
                return Err(FormulaDiagnostic {
                    code: "formula.unexpected_char".to_owned(),
                    message_zh: format!("存在非法字符 '{ch}'"),
                    message_en: format!("Unexpected character '{ch}'"),
                    span: Some(Span {
                        start: byte_idx,
                        end: byte_idx + ch.len_utf8(),
                        line,
                        col: start_col,
                    }),
                });
            }
        };
        let end_byte = byte_idx + consumed;
        i += consumed;
        col += consumed;
        tokens.push(Token {
            kind,
            span: Span {
                start: byte_idx,
                end: end_byte,
                line,
                col: start_col,
            },
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span {
            start: input.len(),
            end: input.len(),
            line,
            col,
        },
    });
    Ok(tokens)
}

/// Schema context for resolving `{Field Name}` / `{fld_xxx}` and performing static type checking.
#[derive(Debug, Clone)]
pub struct FieldSchemaRef {
    pub field_uid: String,
    pub name: String,
    pub field_type: String,
    pub is_sensitive: bool,
    pub currency_code: Option<String>,
    /// If this field is a relation field, the target table's fields (for `REL_*`/`LOOKUP` validation).
    pub target_table_fields: HashMap<String, (String, String, bool)>, // target_field_uid -> (name, field_type, is_sensitive)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledFormula {
    pub expression_canonical: String,
    pub ast: Expr,
    pub inferred_type: StaticType,
    pub referenced_field_uids: Vec<String>,
    /// Cross-table dependencies extracted from `REL_SUM`/`LOOKUP` etc.: `(relation_field_uid, target_field_uid)`.
    pub cross_table_refs: Vec<(String, String)>,
    pub depends_on_sensitive: bool,
}

struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    fields_by_uid: HashMap<String, &'a FieldSchemaRef>,
    fields_by_name: HashMap<String, &'a FieldSchemaRef>,
}

impl<'a> Parser<'a> {
    fn new(tokens: Vec<Token>, schema: &'a [FieldSchemaRef]) -> Self {
        let mut fields_by_uid = HashMap::new();
        let mut fields_by_name = HashMap::new();
        for f in schema {
            fields_by_uid.insert(f.field_uid.clone(), f);
            fields_by_name.insert(f.name.clone(), f);
        }
        Self {
            tokens,
            pos: 0,
            depth: 0,
            fields_by_uid,
            fields_by_name,
        }
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn enter(&mut self, span: Span) -> Result<(), FormulaDiagnostic> {
        self.depth += 1;
        if self.depth > MAX_AST_DEPTH {
            return Err(FormulaDiagnostic {
                code: "formula.max_depth_exceeded".to_owned(),
                message_zh: "公式嵌套层级过深，超出安全限制".to_owned(),
                message_en: "Formula nesting depth exceeds safety limit".to_owned(),
                span: Some(span),
            });
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_expr(&mut self) -> Result<Expr, FormulaDiagnostic> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let mut left = self.parse_and()?;
        while matches!(self.peek().kind, TokenKind::OrOr) {
            let op_tok = self.advance();
            self.enter(op_tok.span)?;
            let right = self.parse_and()?;
            self.leave();
            let span = op_tok.span;
            left = Expr::Binary {
                op: BinaryOp::Or,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let mut left = self.parse_equality()?;
        while matches!(self.peek().kind, TokenKind::AndAnd) {
            let op_tok = self.advance();
            self.enter(op_tok.span)?;
            let right = self.parse_equality()?;
            self.leave();
            let span = op_tok.span;
            left = Expr::Binary {
                op: BinaryOp::And,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::Neq => BinaryOp::Neq,
                _ => break,
            };
            let op_tok = self.advance();
            self.enter(op_tok.span)?;
            let right = self.parse_comparison()?;
            self.leave();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: op_tok.span,
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let mut left = self.parse_additive()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::Lte => BinaryOp::Lte,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::Gte => BinaryOp::Gte,
                _ => break,
            };
            let op_tok = self.advance();
            self.enter(op_tok.span)?;
            let right = self.parse_additive()?;
            self.leave();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: op_tok.span,
            };
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            let op_tok = self.advance();
            self.enter(op_tok.span)?;
            let right = self.parse_multiplicative()?;
            self.leave();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: op_tok.span,
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Mod,
                _ => break,
            };
            let op_tok = self.advance();
            self.enter(op_tok.span)?;
            let right = self.parse_unary()?;
            self.leave();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: op_tok.span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, FormulaDiagnostic> {
        match self.peek().kind {
            TokenKind::Minus => {
                let tok = self.advance();
                self.enter(tok.span)?;
                let inner = self.parse_unary()?;
                self.leave();
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(inner),
                    span: tok.span,
                })
            }
            TokenKind::Bang => {
                let tok = self.advance();
                self.enter(tok.span)?;
                let inner = self.parse_unary()?;
                self.leave();
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(inner),
                    span: tok.span,
                })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, FormulaDiagnostic> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Number(raw) => {
                if Decimal128::parse(&raw).is_none() {
                    return Err(FormulaDiagnostic {
                        code: "formula.invalid_number".to_owned(),
                        message_zh: format!("无效数字字面量 '{raw}'"),
                        message_en: format!("Invalid numeric literal '{raw}'"),
                        span: Some(tok.span),
                    });
                }
                Ok(Expr::Number {
                    raw,
                    span: tok.span,
                })
            }
            TokenKind::Text(value) => Ok(Expr::Text {
                value,
                span: tok.span,
            }),
            TokenKind::FieldRef(raw_ref) => {
                // Canonicalize to stable `field_uid`!
                let resolved = self
                    .fields_by_uid
                    .get(&raw_ref)
                    .or_else(|| self.fields_by_name.get(&raw_ref));
                let Some(field) = resolved else {
                    return Err(FormulaDiagnostic {
                        code: "formula.unknown_field".to_owned(),
                        message_zh: format!("未找到字段引用 {{{raw_ref}}}"),
                        message_en: format!("Unknown field reference {{{raw_ref}}}"),
                        span: Some(tok.span),
                    });
                };
                Ok(Expr::FieldRef {
                    field_uid: field.field_uid.clone(),
                    span: tok.span,
                })
            }
            TokenKind::Ident(ident) => {
                let upper = ident.to_ascii_uppercase();
                if matches!(self.peek().kind, TokenKind::LParen) {
                    self.advance(); // consume '('
                    self.enter(tok.span)?;
                    let mut args = Vec::new();
                    if !matches!(self.peek().kind, TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr()?);
                            if matches!(self.peek().kind, TokenKind::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.peek().kind, TokenKind::RParen) {
                        let bad = self.peek().span;
                        self.leave();
                        return Err(FormulaDiagnostic {
                            code: "formula.expected_rparen".to_owned(),
                            message_zh: format!("函数 {upper} 缺少闭合右括号 ')'"),
                            message_en: format!("Expected closing ')' for function {upper}"),
                            span: Some(bad),
                        });
                    }
                    self.advance(); // consume ')'
                    self.leave();
                    Ok(Expr::Call {
                        name: upper,
                        args,
                        span: tok.span,
                    })
                } else {
                    match upper.as_str() {
                        "TRUE" => Ok(Expr::Bool {
                            value: true,
                            span: tok.span,
                        }),
                        "FALSE" => Ok(Expr::Bool {
                            value: false,
                            span: tok.span,
                        }),
                        "NULL" => Ok(Expr::Null { span: tok.span }),
                        _ => Err(FormulaDiagnostic {
                            code: "formula.unknown_identifier".to_owned(),
                            message_zh: format!(
                                "未识别的标识符 '{ident}'；引用字段请使用 {{{ident}}}，调用函数请加括号"
                            ),
                            message_en: format!(
                                "Unknown identifier '{ident}'; wrap field names in {{{ident}}} or call a function with ()"
                            ),
                            span: Some(tok.span),
                        }),
                    }
                }
            }
            TokenKind::LParen => {
                self.enter(tok.span)?;
                let inner = self.parse_expr()?;
                if !matches!(self.peek().kind, TokenKind::RParen) {
                    let bad = self.peek().span;
                    self.leave();
                    return Err(FormulaDiagnostic {
                        code: "formula.expected_rparen".to_owned(),
                        message_zh: "分组表达式缺少闭合右括号 ')'".to_owned(),
                        message_en: "Expected closing ')'".to_owned(),
                        span: Some(bad),
                    });
                }
                self.advance();
                self.leave();
                Ok(inner)
            }
            _ => Err(FormulaDiagnostic {
                code: "formula.unexpected_token".to_owned(),
                message_zh: "此处语法不完整或存在意外符号".to_owned(),
                message_en: "Unexpected token in expression".to_owned(),
                span: Some(tok.span),
            }),
        }
    }
}

/// Compile, canonicalize (`{fld_xxx}`), and statically type-check a formula expression.
pub fn compile_formula(
    expression: &str,
    schema: &[FieldSchemaRef],
) -> Result<CompiledFormula, FormulaDiagnostic> {
    if expression.trim().is_empty() {
        return Err(FormulaDiagnostic {
            code: "formula.empty".to_owned(),
            message_zh: "公式不能为空".to_owned(),
            message_en: "Formula cannot be empty".to_owned(),
            span: None,
        });
    }
    let tokens = tokenize(expression)?;
    let mut parser = Parser::new(tokens, schema);
    let mut ast = parser.parse_expr()?;
    if !matches!(parser.peek().kind, TokenKind::Eof) {
        return Err(FormulaDiagnostic {
            code: "formula.trailing_tokens".to_owned(),
            message_zh: "公式末尾存在多余的未解析内容".to_owned(),
            message_en: "Unexpected trailing tokens at end of formula".to_owned(),
            span: Some(parser.peek().span),
        });
    }

    let catalog: HashMap<&'static str, FunctionCatalogEntry> = function_catalog()
        .into_iter()
        .map(|e| (e.name, e))
        .collect();
    let schema_map: HashMap<&str, &FieldSchemaRef> =
        schema.iter().map(|f| (f.field_uid.as_str(), f)).collect();

    let mut refs = HashSet::new();
    let mut cross_refs: Vec<(String, String)> = Vec::new();
    let mut depends_on_sensitive = false;

    let inferred_type = typecheck_ast(
        &mut ast,
        &catalog,
        &schema_map,
        &mut refs,
        &mut cross_refs,
        &mut depends_on_sensitive,
    )?;

    let mut referenced_field_uids: Vec<String> = refs.into_iter().collect();
    referenced_field_uids.sort();

    let expression_canonical = format_expr(&ast, None);

    Ok(CompiledFormula {
        expression_canonical,
        ast,
        inferred_type,
        referenced_field_uids,
        cross_table_refs: cross_refs,
        depends_on_sensitive,
    })
}

/// Render a canonical AST using stable `{fld_xxx}` UIDs.
pub fn render_canonical_expression(ast: &Expr) -> String {
    format_expr(ast, None)
}

/// Render a canonical AST back to human-readable display syntax using current field names.
/// Guarantees that after renaming any field, the displayed formula automatically reflects the new name!
pub fn render_display_expression(ast: &Expr, field_names: &HashMap<String, String>) -> String {
    format_expr(ast, Some(field_names))
}

fn format_expr(expr: &Expr, field_names: Option<&HashMap<String, String>>) -> String {
    match expr {
        Expr::Null { .. } => "NULL".to_owned(),
        Expr::Bool { value, .. } => if *value { "TRUE" } else { "FALSE" }.to_owned(),
        Expr::Number { raw, .. } => raw.clone(),
        Expr::Text { value, .. } => {
            let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        }
        Expr::FieldRef { field_uid, .. } => {
            let label = field_names
                .and_then(|m| m.get(field_uid))
                .map(String::as_str)
                .unwrap_or(field_uid.as_str());
            format!("{{{label}}}")
        }
        Expr::Unary { op, expr, .. } => {
            let sym = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            };
            format!("({sym}{})", format_expr(expr, field_names))
        }
        Expr::Binary {
            op, left, right, ..
        } => {
            let sym = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Mod => "%",
                BinaryOp::Eq => "==",
                BinaryOp::Neq => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Lte => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Gte => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
            };
            format!(
                "({} {sym} {})",
                format_expr(left, field_names),
                format_expr(right, field_names)
            )
        }
        Expr::Call { name, args, .. } => {
            let rendered: Vec<String> = args.iter().map(|a| format_expr(a, field_names)).collect();
            format!("{name}({})", rendered.join(", "))
        }
    }
}

fn typecheck_ast(
    expr: &mut Expr,
    catalog: &HashMap<&'static str, FunctionCatalogEntry>,
    schema: &HashMap<&str, &FieldSchemaRef>,
    refs: &mut HashSet<String>,
    cross_refs: &mut Vec<(String, String)>,
    depends_on_sensitive: &mut bool,
) -> Result<StaticType, FormulaDiagnostic> {
    match expr {
        Expr::Null { .. } => Ok(StaticType::Null),
        Expr::Bool { .. } => Ok(StaticType::Bool),
        Expr::Number { .. } => Ok(StaticType::Number),
        Expr::Text { .. } => Ok(StaticType::Text),
        Expr::FieldRef { field_uid, span } => {
            let Some(f) = schema.get(field_uid.as_str()) else {
                return Err(FormulaDiagnostic {
                    code: "formula.unknown_field".to_owned(),
                    message_zh: format!("未找到字段 {field_uid}"),
                    message_en: format!("Unknown field {field_uid}"),
                    span: Some(*span),
                });
            };
            refs.insert(field_uid.clone());
            if f.is_sensitive {
                *depends_on_sensitive = true;
            }
            Ok(StaticType::from_field_type(&f.field_type))
        }
        Expr::Unary { op, expr, span } => {
            let inner = typecheck_ast(
                expr,
                catalog,
                schema,
                refs,
                cross_refs,
                depends_on_sensitive,
            )?;
            match op {
                UnaryOp::Neg => {
                    if !matches!(
                        inner,
                        StaticType::Number
                            | StaticType::Currency
                            | StaticType::Any
                            | StaticType::Null
                    ) {
                        return Err(FormulaDiagnostic {
                            code: "formula.type_mismatch".to_owned(),
                            message_zh: "负号 '-' 仅可用于数值或金额类型".to_owned(),
                            message_en: "Unary '-' requires a numeric or currency operand"
                                .to_owned(),
                            span: Some(*span),
                        });
                    }
                    Ok(inner)
                }
                UnaryOp::Not => Ok(StaticType::Bool),
            }
        }
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => {
            let lt = typecheck_ast(
                left,
                catalog,
                schema,
                refs,
                cross_refs,
                depends_on_sensitive,
            )?;
            let rt = typecheck_ast(
                right,
                catalog,
                schema,
                refs,
                cross_refs,
                depends_on_sensitive,
            )?;
            match op {
                BinaryOp::Add | BinaryOp::Sub => {
                    if matches!(lt, StaticType::Text | StaticType::Bool | StaticType::List)
                        || matches!(rt, StaticType::Text | StaticType::Bool | StaticType::List)
                    {
                        return Err(FormulaDiagnostic {
                            code: "formula.type_mismatch".to_owned(),
                            message_zh: "加减运算符仅支持数值或同币种金额（文本拼接请用 CONCAT）".to_owned(),
                            message_en: "Arithmetic '+'/'-' requires numbers or matching currencies (use CONCAT for text)".to_owned(),
                            span: Some(*span),
                        });
                    }
                    if lt == StaticType::Currency || rt == StaticType::Currency {
                        Ok(StaticType::Currency)
                    } else {
                        Ok(StaticType::Number)
                    }
                }
                BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                    if matches!(lt, StaticType::Text | StaticType::Bool)
                        || matches!(rt, StaticType::Text | StaticType::Bool)
                    {
                        return Err(FormulaDiagnostic {
                            code: "formula.type_mismatch".to_owned(),
                            message_zh: "乘除与取余运算仅支持数值或金额".to_owned(),
                            message_en: "Operators '*', '/', '%' require numeric/currency operands"
                                .to_owned(),
                            span: Some(*span),
                        });
                    }
                    if lt == StaticType::Currency || rt == StaticType::Currency {
                        Ok(StaticType::Currency)
                    } else {
                        Ok(StaticType::Number)
                    }
                }
                BinaryOp::Eq
                | BinaryOp::Neq
                | BinaryOp::Lt
                | BinaryOp::Lte
                | BinaryOp::Gt
                | BinaryOp::Gte
                | BinaryOp::And
                | BinaryOp::Or => Ok(StaticType::Bool),
            }
        }
        Expr::Call { name, args, span } => {
            let Some(entry) = catalog.get(name.as_str()) else {
                return Err(FormulaDiagnostic {
                    code: "formula.unknown_function".to_owned(),
                    message_zh: format!("不支持的函数 '{name}'"),
                    message_en: format!("Unsupported function '{name}'"),
                    span: Some(*span),
                });
            };
            if args.len() < entry.min_args {
                return Err(FormulaDiagnostic {
                    code: "formula.arity_too_few".to_owned(),
                    message_zh: format!(
                        "函数 {name} 至少需要 {} 个参数，实际传入 {} 个",
                        entry.min_args,
                        args.len()
                    ),
                    message_en: format!(
                        "Function {name} requires at least {} argument(s), got {}",
                        entry.min_args,
                        args.len()
                    ),
                    span: Some(*span),
                });
            }
            if let Some(max) = entry.max_args
                && args.len() > max
            {
                return Err(FormulaDiagnostic {
                    code: "formula.arity_too_many".to_owned(),
                    message_zh: format!(
                        "函数 {name} 最多接受 {max} 个参数，实际传入 {} 个",
                        args.len()
                    ),
                    message_en: format!(
                        "Function {name} accepts at most {max} argument(s), got {}",
                        args.len()
                    ),
                    span: Some(*span),
                });
            }

            let mut arg_types = Vec::with_capacity(args.len());
            for arg in args.iter_mut() {
                arg_types.push(typecheck_ast(
                    arg,
                    catalog,
                    schema,
                    refs,
                    cross_refs,
                    depends_on_sensitive,
                )?);
            }

            // Relation helpers: validate relation field + extract cross-table target field dependency!
            if matches!(
                name.as_str(),
                "REL_COUNT" | "REL_SUM" | "REL_AVG" | "REL_MIN" | "REL_MAX" | "LOOKUP"
            ) {
                let (rel_uid, arg_span) = match &args[0] {
                    Expr::FieldRef { field_uid, span } => (field_uid.clone(), *span),
                    _ => {
                        return Err(FormulaDiagnostic {
                            code: "formula.relation_arg_required".to_owned(),
                            message_zh: format!("函数 {name} 的首个参数必须是关联字段引用"),
                            message_en: format!(
                                "First argument of {name} must be a relation field reference"
                            ),
                            span: Some(*span),
                        });
                    }
                };
                let rel_field = schema
                    .get(rel_uid.as_str())
                    .ok_or_else(|| FormulaDiagnostic {
                        code: "formula.unknown_field".to_owned(),
                        message_zh: format!("未找到关联字段 {rel_uid}"),
                        message_en: format!("Unknown relation field {rel_uid}"),
                        span: Some(arg_span),
                    })?;
                if rel_field.field_type != "relation" {
                    return Err(FormulaDiagnostic {
                        code: "formula.not_a_relation_field".to_owned(),
                        message_zh: format!("字段 {{{}}} 不是关联字段", rel_field.name),
                        message_en: format!("Field {{{}}} is not a relation field", rel_field.name),
                        span: Some(arg_span),
                    });
                }
                if args.len() == 2 {
                    if let Expr::Text {
                        value: target_ref,
                        span: arg2_span,
                    } = &mut args[1]
                    {
                        if let Some((_tname, _tft, is_sens)) =
                            rel_field.target_table_fields.get(target_ref.as_str())
                        {
                            if *is_sens {
                                *depends_on_sensitive = true;
                            }
                            cross_refs.push((rel_uid, target_ref.clone()));
                        } else if let Some((resolved_uid, (_tname, _tft, is_sens))) = rel_field
                            .target_table_fields
                            .iter()
                            .find(|(_, (tname, _, _))| tname == target_ref.as_str())
                        {
                            if *is_sens {
                                *depends_on_sensitive = true;
                            }
                            *target_ref = resolved_uid.clone();
                            cross_refs.push((rel_uid, resolved_uid.clone()));
                        } else if !rel_field.target_table_fields.is_empty() {
                            return Err(FormulaDiagnostic {
                                code: "formula.unknown_target_field".to_owned(),
                                message_zh: format!("目标表中未找到字段 '{target_ref}'"),
                                message_en: format!("Unknown target table field '{target_ref}'"),
                                span: Some(*arg2_span),
                            });
                        } else {
                            cross_refs.push((rel_uid, target_ref.clone()));
                        }
                    } else {
                        return Err(FormulaDiagnostic {
                            code: "formula.target_field_literal_required".to_owned(),
                            message_zh: format!("函数 {name} 的第二个参数必须是目标字段标识字符串"),
                            message_en: format!(
                                "Second argument of {name} must be a target field UID string"
                            ),
                            span: Some(*span),
                        });
                    }
                }
            }

            // Infer return type for IF/COALESCE/IFERROR/SUM
            let ret = match name.as_str() {
                "IF" => {
                    if arg_types[1] == arg_types[2] {
                        arg_types[1]
                    } else {
                        StaticType::Any
                    }
                }
                "IFERROR" => arg_types[0],
                "SUM" => {
                    if arg_types.contains(&StaticType::Currency) {
                        StaticType::Currency
                    } else {
                        StaticType::Number
                    }
                }
                _ => entry.return_type,
            };
            Ok(ret)
        }
    }
}

/// T077: Detect cycles in a field dependency graph (same-table OR cross-table) and return the
/// FULL cycle path (e.g. `["fld_a", "fld_b", "fld_c", "fld_a"]` and `"A -> B -> C -> A"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CycleReport {
    pub cycle_field_uids: Vec<String>,
    pub cycle_path_display: String,
}

pub fn detect_dependency_cycle(
    proposed_consumer: &str,
    proposed_dependencies: &[String],
    existing_graph: &HashMap<String, Vec<String>>,
    field_labels: &HashMap<String, String>,
) -> Option<CycleReport> {
    // Build graph with the proposed edge list replacing `proposed_consumer`'s outgoing edges.
    let mut graph = existing_graph.clone();
    graph.insert(proposed_consumer.to_owned(), proposed_dependencies.to_vec());

    // DFS from `proposed_consumer` looking for a path back to `proposed_consumer` (or any cycle reachable from it).
    let mut path: Vec<String> = Vec::new();
    let mut on_stack: HashMap<String, usize> = HashMap::new();
    let mut visited: HashSet<String> = HashSet::new();

    fn dfs(
        node: &str,
        graph: &HashMap<String, Vec<String>>,
        path: &mut Vec<String>,
        on_stack: &mut HashMap<String, usize>,
        visited: &mut HashSet<String>,
    ) -> Option<Vec<String>> {
        on_stack.insert(node.to_owned(), path.len());
        path.push(node.to_owned());

        if let Some(neighbors) = graph.get(node) {
            for next in neighbors {
                if let Some(&start_idx) = on_stack.get(next) {
                    let mut cycle = path[start_idx..].to_vec();
                    cycle.push(next.clone());
                    return Some(cycle);
                }
                if !visited.contains(next)
                    && let Some(cycle) = dfs(next, graph, path, on_stack, visited)
                {
                    return Some(cycle);
                }
            }
        }

        path.pop();
        on_stack.remove(node);
        visited.insert(node.to_owned());
        None
    }

    dfs(
        proposed_consumer,
        &graph,
        &mut path,
        &mut on_stack,
        &mut visited,
    )
    .map(|cycle_uids| {
        let display = cycle_uids
            .iter()
            .map(|uid| {
                field_labels
                    .get(uid)
                    .cloned()
                    .unwrap_or_else(|| uid.clone())
            })
            .collect::<Vec<_>>()
            .join(" -> ");
        CycleReport {
            cycle_field_uids: cycle_uids,
            cycle_path_display: display,
        }
    })
}

// ============================================================================
// T078: Runtime Values & Deterministic Restricted Evaluator
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FormulaValue {
    /// Strictly distinct from `Number(0)` and `Text("")`.
    Null,
    Bool {
        value: bool,
    },
    Number {
        value: Decimal128,
    },
    Currency {
        amount: Decimal128,
        currency: String,
    },
    Text {
        value: String,
    },
    /// Calendar date as days since Unix epoch (1970-01-01), immune to timezone shifts.
    Date {
        epoch_days: i64,
    },
    /// UTC timestamp in milliseconds.
    DateTime {
        epoch_ms: i64,
    },
    List {
        items: Vec<FormulaValue>,
    },
    Error {
        code: String,
        detail: String,
    },
    /// Sensitive column redaction taint; propagates through ALL expressions (never bypassed!).
    Redacted,
}

impl FormulaValue {
    pub fn err(code: &str, detail: impl Into<String>) -> Self {
        Self::Error {
            code: code.to_owned(),
            detail: detail.into(),
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error { .. })
    }

    pub fn is_redacted(&self) -> bool {
        matches!(self, Self::Redacted)
    }

    pub fn to_json_value(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool { value } => Value::Bool(*value),
            Self::Number { value } => Value::String(value.format_canonical()),
            Self::Currency { amount, currency } => serde_json::json!({
                "amount": amount.format_fixed(2),
                "currency": currency,
            }),
            Self::Text { value } => Value::String(value.clone()),
            Self::Date { epoch_days } => {
                Value::String(format_epoch_days(*epoch_days, "YYYY-MM-DD"))
            }
            Self::DateTime { epoch_ms } => Value::String(format_epoch_ms_rfc3339(*epoch_ms)),
            Self::List { items } => Value::Array(items.iter().map(Self::to_json_value).collect()),
            Self::Error { code, detail } => serde_json::json!({ "error": code, "detail": detail }),
            Self::Redacted => serde_json::json!({ "redacted": true }),
        }
    }

    pub fn type_tag(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool { .. } => "bool",
            Self::Number { .. } => "number",
            Self::Currency { .. } => "currency",
            Self::Text { .. } => "text",
            Self::Date { .. } => "date",
            Self::DateTime { .. } => "datetime",
            Self::List { .. } => "list",
            Self::Error { .. } => "error",
            Self::Redacted => "redacted",
        }
    }
}

/// Provider for relation helper functions (`REL_COUNT`, `REL_SUM`, `REL_AVG`, `REL_MIN`, `REL_MAX`, `LOOKUP`).
pub trait RelationEvalProvider {
    fn rel_count(&self, relation_field_uid: &str) -> FormulaValue;
    fn rel_lookup(&self, relation_field_uid: &str, target_field_uid: &str) -> FormulaValue;
}

pub struct EmptyRelationProvider;
impl RelationEvalProvider for EmptyRelationProvider {
    fn rel_count(&self, _relation_field_uid: &str) -> FormulaValue {
        FormulaValue::Number {
            value: Decimal128::zero(),
        }
    }
    fn rel_lookup(&self, _relation_field_uid: &str, _target_field_uid: &str) -> FormulaValue {
        FormulaValue::List { items: Vec::new() }
    }
}

pub struct EvalContext<'a> {
    pub fields: &'a HashMap<String, FormulaValue>,
    pub today_epoch_days: i64,
    pub now_epoch_ms: i64,
    pub relations: &'a dyn RelationEvalProvider,
    steps: usize,
}

impl<'a> EvalContext<'a> {
    pub fn new(
        fields: &'a HashMap<String, FormulaValue>,
        today_epoch_days: i64,
        now_epoch_ms: i64,
        relations: &'a dyn RelationEvalProvider,
    ) -> Self {
        Self {
            fields,
            today_epoch_days,
            now_epoch_ms,
            relations,
            steps: 0,
        }
    }

    fn tick(&mut self) -> Result<(), FormulaValue> {
        self.steps += 1;
        if self.steps > MAX_EVAL_STEPS {
            Err(FormulaValue::err(
                "formula.step_budget_exceeded",
                "formula evaluation exceeded step limit",
            ))
        } else {
            Ok(())
        }
    }
}

pub fn eval_ast(expr: &Expr, ctx: &mut EvalContext<'_>) -> FormulaValue {
    if let Err(e) = ctx.tick() {
        return e;
    }
    match expr {
        Expr::Null { .. } => FormulaValue::Null,
        Expr::Bool { value, .. } => FormulaValue::Bool { value: *value },
        Expr::Number { raw, .. } => match Decimal128::parse(raw) {
            Some(value) => FormulaValue::Number { value },
            None => FormulaValue::err("formula.invalid_number", format!("invalid number '{raw}'")),
        },
        Expr::Text { value, .. } => FormulaValue::Text {
            value: value.clone(),
        },
        Expr::FieldRef { field_uid, .. } => ctx
            .fields
            .get(field_uid)
            .cloned()
            .unwrap_or(FormulaValue::Null),
        Expr::Unary { op, expr, .. } => {
            let v = eval_ast(expr, ctx);
            if v.is_redacted() || v.is_error() {
                return v;
            }
            match op {
                UnaryOp::Neg => match v {
                    FormulaValue::Null => FormulaValue::Null,
                    FormulaValue::Number { value } => value
                        .neg()
                        .map(|n| FormulaValue::Number { value: n })
                        .unwrap_or_else(|| {
                            FormulaValue::err("formula.overflow", "negation overflow")
                        }),
                    FormulaValue::Currency { amount, currency } => amount
                        .neg()
                        .map(|a| FormulaValue::Currency {
                            amount: a,
                            currency,
                        })
                        .unwrap_or_else(|| {
                            FormulaValue::err("formula.overflow", "negation overflow")
                        }),
                    _ => FormulaValue::err(
                        "formula.type_error",
                        "unary '-' requires number or currency",
                    ),
                },
                UnaryOp::Not => match v {
                    FormulaValue::Bool { value } => FormulaValue::Bool { value: !value },
                    FormulaValue::Null => FormulaValue::Bool { value: true },
                    _ => FormulaValue::err("formula.type_error", "NOT requires boolean"),
                },
            }
        }
        Expr::Binary {
            op, left, right, ..
        } => eval_binary(op, left, right, ctx),
        Expr::Call { name, args, .. } => eval_call(name, args, ctx),
    }
}

fn eval_binary(
    op: &BinaryOp,
    left: &Expr,
    right: &Expr,
    ctx: &mut EvalContext<'_>,
) -> FormulaValue {
    // Short-circuit boolean operators while STILL preserving Redacted on evaluated operand
    match op {
        BinaryOp::And => {
            let lv = eval_ast(left, ctx);
            if lv.is_redacted() || lv.is_error() {
                return lv;
            }
            let lb = match lv {
                FormulaValue::Bool { value } => value,
                FormulaValue::Null => false,
                _ => return FormulaValue::err("formula.type_error", "AND requires boolean"),
            };
            if !lb {
                return FormulaValue::Bool { value: false };
            }
            let rv = eval_ast(right, ctx);
            if rv.is_redacted() || rv.is_error() {
                return rv;
            }
            match rv {
                FormulaValue::Bool { value } => FormulaValue::Bool { value },
                FormulaValue::Null => FormulaValue::Bool { value: false },
                _ => FormulaValue::err("formula.type_error", "AND requires boolean"),
            }
        }
        BinaryOp::Or => {
            let lv = eval_ast(left, ctx);
            if lv.is_redacted() || lv.is_error() {
                return lv;
            }
            let lb = match lv {
                FormulaValue::Bool { value } => value,
                FormulaValue::Null => false,
                _ => return FormulaValue::err("formula.type_error", "OR requires boolean"),
            };
            if lb {
                return FormulaValue::Bool { value: true };
            }
            let rv = eval_ast(right, ctx);
            if rv.is_redacted() || rv.is_error() {
                return rv;
            }
            match rv {
                FormulaValue::Bool { value } => FormulaValue::Bool { value },
                FormulaValue::Null => FormulaValue::Bool { value: false },
                _ => FormulaValue::err("formula.type_error", "OR requires boolean"),
            }
        }
        _ => {
            let lv = eval_ast(left, ctx);
            if lv.is_redacted() || lv.is_error() {
                return lv;
            }
            let rv = eval_ast(right, ctx);
            if rv.is_redacted() || rv.is_error() {
                return rv;
            }
            match op {
                BinaryOp::Add => eval_add(lv, rv),
                BinaryOp::Sub => eval_sub(lv, rv),
                BinaryOp::Mul => eval_mul(lv, rv),
                BinaryOp::Div => eval_div(lv, rv),
                BinaryOp::Mod => eval_mod(lv, rv),
                BinaryOp::Eq => eval_eq(&lv, &rv, false),
                BinaryOp::Neq => eval_eq(&lv, &rv, true),
                BinaryOp::Lt | BinaryOp::Lte | BinaryOp::Gt | BinaryOp::Gte => {
                    eval_ord(op, &lv, &rv)
                }
                BinaryOp::And | BinaryOp::Or => unreachable!(),
            }
        }
    }
}

fn eval_add(lv: FormulaValue, rv: FormulaValue) -> FormulaValue {
    match (lv, rv) {
        (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => a
            .add(b)
            .map(|v| FormulaValue::Number { value: v })
            .unwrap_or_else(|| FormulaValue::err("formula.overflow", "addition overflow")),
        (
            FormulaValue::Currency {
                amount: a,
                currency: ca,
            },
            FormulaValue::Currency {
                amount: b,
                currency: cb,
            },
        ) => {
            if ca != cb {
                return FormulaValue::err(
                    "currency.mixed_without_fx",
                    format!("cannot add {ca} and {cb} without FX rate"),
                );
            }
            a.add(b)
                .map(|amount| FormulaValue::Currency {
                    amount,
                    currency: ca,
                })
                .unwrap_or_else(|| {
                    FormulaValue::err("formula.overflow", "currency addition overflow")
                })
        }
        (FormulaValue::Currency { .. }, FormulaValue::Number { .. })
        | (FormulaValue::Number { .. }, FormulaValue::Currency { .. }) => FormulaValue::err(
            "currency.mixed_with_scalar",
            "cannot add plain number to currency without explicit currency",
        ),
        _ => FormulaValue::err(
            "formula.type_error",
            "'+' requires numbers or matching currencies",
        ),
    }
}

fn eval_sub(lv: FormulaValue, rv: FormulaValue) -> FormulaValue {
    match (lv, rv) {
        (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => a
            .sub(b)
            .map(|v| FormulaValue::Number { value: v })
            .unwrap_or_else(|| FormulaValue::err("formula.overflow", "subtraction overflow")),
        (
            FormulaValue::Currency {
                amount: a,
                currency: ca,
            },
            FormulaValue::Currency {
                amount: b,
                currency: cb,
            },
        ) => {
            if ca != cb {
                return FormulaValue::err(
                    "currency.mixed_without_fx",
                    format!("cannot subtract {cb} from {ca} without FX rate"),
                );
            }
            a.sub(b)
                .map(|amount| FormulaValue::Currency {
                    amount,
                    currency: ca,
                })
                .unwrap_or_else(|| {
                    FormulaValue::err("formula.overflow", "currency subtraction overflow")
                })
        }
        (FormulaValue::Currency { .. }, FormulaValue::Number { .. })
        | (FormulaValue::Number { .. }, FormulaValue::Currency { .. }) => FormulaValue::err(
            "currency.mixed_with_scalar",
            "cannot subtract plain number and currency without explicit currency",
        ),
        _ => FormulaValue::err(
            "formula.type_error",
            "'-' requires numbers or matching currencies",
        ),
    }
}

fn eval_mul(lv: FormulaValue, rv: FormulaValue) -> FormulaValue {
    match (lv, rv) {
        (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => a
            .mul(b)
            .map(|v| FormulaValue::Number { value: v })
            .unwrap_or_else(|| FormulaValue::err("formula.overflow", "multiplication overflow")),
        (FormulaValue::Currency { amount, currency }, FormulaValue::Number { value: factor })
        | (FormulaValue::Number { value: factor }, FormulaValue::Currency { amount, currency }) => {
            amount
                .mul(factor)
                .map(|a| FormulaValue::Currency {
                    amount: a,
                    currency,
                })
                .unwrap_or_else(|| {
                    FormulaValue::err("formula.overflow", "currency multiply overflow")
                })
        }
        (FormulaValue::Currency { .. }, FormulaValue::Currency { .. }) => FormulaValue::err(
            "currency.invalid_mul",
            "cannot multiply two currency values together",
        ),
        _ => FormulaValue::err("formula.type_error", "'*' requires numbers"),
    }
}

fn eval_div(lv: FormulaValue, rv: FormulaValue) -> FormulaValue {
    match (lv, rv) {
        (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => {
            if b.is_zero() {
                return FormulaValue::err("formula.div_by_zero", "division by zero");
            }
            a.div(b, 8)
                .map(|v| FormulaValue::Number { value: v })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "division overflow"))
        }
        (FormulaValue::Currency { amount, currency }, FormulaValue::Number { value: b }) => {
            if b.is_zero() {
                return FormulaValue::err("formula.div_by_zero", "division by zero");
            }
            amount
                .div(b, 4)
                .map(|a| FormulaValue::Currency {
                    amount: a,
                    currency,
                })
                .unwrap_or_else(|| {
                    FormulaValue::err("formula.overflow", "currency division overflow")
                })
        }
        (
            FormulaValue::Currency {
                amount: a,
                currency: ca,
            },
            FormulaValue::Currency {
                amount: b,
                currency: cb,
            },
        ) => {
            if ca != cb {
                return FormulaValue::err(
                    "currency.mixed_without_fx",
                    format!("cannot divide {ca} by {cb} without FX rate"),
                );
            }
            if b.is_zero() {
                return FormulaValue::err("formula.div_by_zero", "division by zero");
            }
            a.div(b, 8)
                .map(|v| FormulaValue::Number { value: v })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "division overflow"))
        }
        _ => FormulaValue::err(
            "formula.type_error",
            "'/' requires numeric/currency operands",
        ),
    }
}

fn eval_mod(lv: FormulaValue, rv: FormulaValue) -> FormulaValue {
    match (lv, rv) {
        (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => {
            if b.is_zero() {
                return FormulaValue::err("formula.div_by_zero", "modulo by zero");
            }
            a.rem(b)
                .map(|v| FormulaValue::Number { value: v })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "modulo overflow"))
        }
        _ => FormulaValue::err("formula.type_error", "MOD requires numbers"),
    }
}

/// Strict equality: `Null != 0`, `Null != ""`, `0 != ""`. Cross-currency returns Error!
fn eval_eq(lv: &FormulaValue, rv: &FormulaValue, invert: bool) -> FormulaValue {
    let eq = match (lv, rv) {
        (FormulaValue::Null, FormulaValue::Null) => true,
        (FormulaValue::Bool { value: a }, FormulaValue::Bool { value: b }) => a == b,
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => {
            a.cmp_exact(*b).is_eq()
        }
        (
            FormulaValue::Currency {
                amount: a,
                currency: ca,
            },
            FormulaValue::Currency {
                amount: b,
                currency: cb,
            },
        ) => {
            if ca != cb {
                return FormulaValue::err(
                    "currency.mixed_without_fx",
                    format!("cannot compare {ca} and {cb} without FX rate"),
                );
            }
            a.cmp_exact(*b).is_eq()
        }
        (FormulaValue::Text { value: a }, FormulaValue::Text { value: b }) => a == b,
        (FormulaValue::Date { epoch_days: a }, FormulaValue::Date { epoch_days: b }) => a == b,
        (FormulaValue::DateTime { epoch_ms: a }, FormulaValue::DateTime { epoch_ms: b }) => a == b,
        _ => false,
    };
    FormulaValue::Bool {
        value: if invert { !eq } else { eq },
    }
}

fn eval_ord(op: &BinaryOp, lv: &FormulaValue, rv: &FormulaValue) -> FormulaValue {
    if matches!(lv, FormulaValue::Null) || matches!(rv, FormulaValue::Null) {
        return FormulaValue::Bool { value: false };
    }
    let ord = match (lv, rv) {
        (FormulaValue::Number { value: a }, FormulaValue::Number { value: b }) => a.cmp_exact(*b),
        (
            FormulaValue::Currency {
                amount: a,
                currency: ca,
            },
            FormulaValue::Currency {
                amount: b,
                currency: cb,
            },
        ) => {
            if ca != cb {
                return FormulaValue::err(
                    "currency.mixed_without_fx",
                    format!("cannot compare {ca} and {cb} without FX rate"),
                );
            }
            a.cmp_exact(*b)
        }
        (FormulaValue::Text { value: a }, FormulaValue::Text { value: b }) => a.cmp(b),
        (FormulaValue::Date { epoch_days: a }, FormulaValue::Date { epoch_days: b }) => a.cmp(b),
        (FormulaValue::DateTime { epoch_ms: a }, FormulaValue::DateTime { epoch_ms: b }) => {
            a.cmp(b)
        }
        _ => return FormulaValue::err("formula.type_error", "cannot compare incompatible types"),
    };
    let res = match op {
        BinaryOp::Lt => ord.is_lt(),
        BinaryOp::Lte => ord.is_le(),
        BinaryOp::Gt => ord.is_gt(),
        BinaryOp::Gte => ord.is_ge(),
        _ => false,
    };
    FormulaValue::Bool { value: res }
}

fn eval_call(name: &str, args: &[Expr], ctx: &mut EvalContext<'_>) -> FormulaValue {
    // 1. Short-circuit / special forms first
    match name {
        "IF" => {
            let cond = eval_ast(&args[0], ctx);
            if cond.is_redacted() || cond.is_error() {
                return cond;
            }
            let truthy = match cond {
                FormulaValue::Bool { value } => value,
                FormulaValue::Null => false,
                _ => {
                    return FormulaValue::err("formula.type_error", "IF condition must be boolean");
                }
            };
            return if truthy {
                eval_ast(&args[1], ctx)
            } else {
                eval_ast(&args[2], ctx)
            };
        }
        "IFERROR" => {
            let primary = eval_ast(&args[0], ctx);
            // CRITICAL: NEVER let IFERROR catch Redacted (sensitive column protection)!
            if primary.is_redacted() {
                return FormulaValue::Redacted;
            }
            return if primary.is_error() {
                eval_ast(&args[1], ctx)
            } else {
                primary
            };
        }
        "SWITCH" => {
            let target = eval_ast(&args[0], ctx);
            if target.is_redacted() || target.is_error() {
                return target;
            }
            let rest = &args[1..];
            let mut idx = 0;
            while idx + 1 < rest.len() {
                let case_val = eval_ast(&rest[idx], ctx);
                if case_val.is_redacted() || case_val.is_error() {
                    return case_val;
                }
                match eval_eq(&target, &case_val, false) {
                    FormulaValue::Bool { value: true } => return eval_ast(&rest[idx + 1], ctx),
                    FormulaValue::Error { code, detail } => {
                        return FormulaValue::Error { code, detail };
                    }
                    _ => {}
                }
                idx += 2;
            }
            if idx < rest.len() {
                return eval_ast(&rest[idx], ctx);
            }
            return FormulaValue::Null;
        }
        "COALESCE" => {
            for a in args {
                let v = eval_ast(a, ctx);
                if v.is_redacted() || v.is_error() {
                    return v;
                }
                if !matches!(v, FormulaValue::Null) {
                    return v;
                }
            }
            return FormulaValue::Null;
        }
        "AND" => {
            for a in args {
                let v = eval_ast(a, ctx);
                if v.is_redacted() || v.is_error() {
                    return v;
                }
                match v {
                    FormulaValue::Bool { value: true } => {}
                    FormulaValue::Bool { value: false } | FormulaValue::Null => {
                        return FormulaValue::Bool { value: false };
                    }
                    _ => return FormulaValue::err("formula.type_error", "AND requires boolean"),
                }
            }
            return FormulaValue::Bool { value: true };
        }
        "OR" => {
            for a in args {
                let v = eval_ast(a, ctx);
                if v.is_redacted() || v.is_error() {
                    return v;
                }
                match v {
                    FormulaValue::Bool { value: true } => {
                        return FormulaValue::Bool { value: true };
                    }
                    FormulaValue::Bool { value: false } | FormulaValue::Null => {}
                    _ => return FormulaValue::err("formula.type_error", "OR requires boolean"),
                }
            }
            return FormulaValue::Bool { value: false };
        }
        "REL_COUNT" | "REL_SUM" | "REL_AVG" | "REL_MIN" | "REL_MAX" | "LOOKUP" => {
            return eval_relation_fn(name, args, ctx);
        }
        _ => {}
    }

    // 2. Eagerly evaluate arguments for all remaining functions (propagating Redacted/Error!)
    let mut vals = Vec::with_capacity(args.len());
    for a in args {
        let v = eval_ast(a, ctx);
        if v.is_redacted() || v.is_error() {
            return v;
        }
        vals.push(v);
    }

    match name {
        // Null helpers
        "BLANK" => FormulaValue::Null,
        "ISBLANK" => FormulaValue::Bool {
            // Strictly true ONLY for Null — 0 and "" return FALSE!
            value: matches!(vals[0], FormulaValue::Null),
        },
        // Logic
        "NOT" => match &vals[0] {
            FormulaValue::Bool { value } => FormulaValue::Bool { value: !value },
            FormulaValue::Null => FormulaValue::Bool { value: true },
            _ => FormulaValue::err("formula.type_error", "NOT requires boolean"),
        },
        // Arithmetic
        "SUM" => eval_sum_slice(&vals),
        "ABS" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Number { value } => value
                .abs()
                .map(|v| FormulaValue::Number { value: v })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "ABS overflow")),
            FormulaValue::Currency { amount, currency } => amount
                .abs()
                .map(|a| FormulaValue::Currency {
                    amount: a,
                    currency: currency.clone(),
                })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "ABS overflow")),
            _ => FormulaValue::err("formula.type_error", "ABS requires number or currency"),
        },
        "MOD" => eval_mod(vals[0].clone(), vals[1].clone()),
        "POW" => match (&vals[0], &vals[1]) {
            (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
            (FormulaValue::Number { value: base }, FormulaValue::Number { value: exp }) => {
                if exp.normalize().scale != 0 {
                    return FormulaValue::err("formula.type_error", "POW exponent must be integer");
                }
                let Some(e_i64) = exp.to_i64_trunc() else {
                    return FormulaValue::err("formula.overflow", "POW exponent out of range");
                };
                let Ok(e_i32) = i32::try_from(e_i64) else {
                    return FormulaValue::err("formula.overflow", "POW exponent out of range");
                };
                if base.is_zero() && e_i32 < 0 {
                    return FormulaValue::err(
                        "formula.div_by_zero",
                        "zero cannot be raised to a negative power",
                    );
                }
                base.pow_int(e_i32)
                    .map(|v| FormulaValue::Number { value: v })
                    .unwrap_or_else(|| FormulaValue::err("formula.overflow", "POW overflow"))
            }
            _ => FormulaValue::err("formula.type_error", "POW requires numbers"),
        },
        // Rounding
        "ROUND" | "ROUNDUP" | "ROUNDDOWN" => {
            if matches!(vals[0], FormulaValue::Null) || matches!(vals[1], FormulaValue::Null) {
                return FormulaValue::Null;
            }
            let digits = match &vals[1] {
                FormulaValue::Number { value } => match value.to_i64_trunc() {
                    Some(d) => d,
                    None => return FormulaValue::err("formula.type_error", "digits out of range"),
                },
                _ => return FormulaValue::err("formula.type_error", "digits must be integer"),
            };
            let apply = |d: Decimal128| match name {
                "ROUND" => d.round_half_up(digits),
                "ROUNDUP" => d.round_away_from_zero(digits),
                "ROUNDDOWN" => d.round_toward_zero(digits),
                _ => unreachable!(),
            };
            match &vals[0] {
                FormulaValue::Number { value } => apply(*value)
                    .map(|v| FormulaValue::Number { value: v })
                    .unwrap_or_else(|| FormulaValue::err("formula.overflow", "rounding overflow")),
                FormulaValue::Currency { amount, currency } => apply(*amount)
                    .map(|a| FormulaValue::Currency {
                        amount: a,
                        currency: currency.clone(),
                    })
                    .unwrap_or_else(|| FormulaValue::err("formula.overflow", "rounding overflow")),
                _ => {
                    FormulaValue::err("formula.type_error", "rounding requires number or currency")
                }
            }
        }
        "FLOOR" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Number { value } => value
                .floor_int()
                .map(|v| FormulaValue::Number { value: v })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "FLOOR overflow")),
            _ => FormulaValue::err("formula.type_error", "FLOOR requires number"),
        },
        "CEIL" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Number { value } => value
                .ceil_int()
                .map(|v| FormulaValue::Number { value: v })
                .unwrap_or_else(|| FormulaValue::err("formula.overflow", "CEIL overflow")),
            _ => FormulaValue::err("formula.type_error", "CEIL requires number"),
        },
        // Text
        "CONCAT" => {
            let mut out = String::new();
            for v in &vals {
                match v {
                    FormulaValue::Null => {}
                    FormulaValue::Text { value } => out.push_str(value),
                    FormulaValue::Number { value } => out.push_str(&value.format_canonical()),
                    FormulaValue::Currency { amount, currency } => {
                        out.push_str(currency);
                        out.push(' ');
                        out.push_str(&amount.format_fixed(2));
                    }
                    FormulaValue::Bool { value } => {
                        out.push_str(if *value { "TRUE" } else { "FALSE" })
                    }
                    FormulaValue::Date { epoch_days } => {
                        out.push_str(&format_epoch_days(*epoch_days, "YYYY-MM-DD"))
                    }
                    FormulaValue::DateTime { epoch_ms } => {
                        out.push_str(&format_epoch_ms_rfc3339(*epoch_ms))
                    }
                    FormulaValue::List { items } => {
                        let mut parts = Vec::with_capacity(items.len());
                        for it in items {
                            if it.is_redacted() || it.is_error() {
                                return it.clone();
                            }
                            parts.push(match it {
                                FormulaValue::Text { value } => value.clone(),
                                FormulaValue::Null => String::new(),
                                other => other.to_json_value().to_string(),
                            });
                        }
                        out.push_str(&parts.join(", "));
                    }
                    FormulaValue::Error { .. } | FormulaValue::Redacted => unreachable!(),
                }
            }
            FormulaValue::Text { value: out }
        }
        "LEN" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Text { value } => FormulaValue::Number {
                value: Decimal128::from_i64(value.chars().count() as i64),
            },
            _ => FormulaValue::err("formula.type_error", "LEN requires text"),
        },
        "LEFT" => match (&vals[0], &vals[1]) {
            (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
            (FormulaValue::Text { value }, FormulaValue::Number { value: n }) => {
                if n.is_negative() {
                    return FormulaValue::err("formula.invalid_arg", "LEFT count must be >= 0");
                }
                let Some(raw_count) = n.to_i64_trunc() else {
                    return FormulaValue::err("formula.invalid_arg", "LEFT count out of range");
                };
                let count = raw_count as usize;
                FormulaValue::Text {
                    value: value.chars().take(count).collect(),
                }
            }
            _ => FormulaValue::err("formula.type_error", "LEFT requires (text, number)"),
        },
        "RIGHT" => match (&vals[0], &vals[1]) {
            (FormulaValue::Null, _) | (_, FormulaValue::Null) => FormulaValue::Null,
            (FormulaValue::Text { value }, FormulaValue::Number { value: n }) => {
                if n.is_negative() {
                    return FormulaValue::err("formula.invalid_arg", "RIGHT count must be >= 0");
                }
                let Some(raw_count) = n.to_i64_trunc() else {
                    return FormulaValue::err("formula.invalid_arg", "RIGHT count out of range");
                };
                let count = raw_count as usize;
                let chars: Vec<char> = value.chars().collect();
                let start = chars.len().saturating_sub(count);
                FormulaValue::Text {
                    value: chars[start..].iter().collect(),
                }
            }
            _ => FormulaValue::err("formula.type_error", "RIGHT requires (text, number)"),
        },
        "MID" => match (&vals[0], &vals[1], &vals[2]) {
            (FormulaValue::Null, _, _)
            | (_, FormulaValue::Null, _)
            | (_, _, FormulaValue::Null) => FormulaValue::Null,
            (
                FormulaValue::Text { value },
                FormulaValue::Number { value: start },
                FormulaValue::Number { value: len },
            ) => {
                let Some(start_1) = start.to_i64_trunc() else {
                    return FormulaValue::err("formula.invalid_arg", "MID start out of range");
                };
                if start.is_negative() || start_1 < 1 {
                    return FormulaValue::err("formula.invalid_arg", "MID start must be >= 1");
                }
                if len.is_negative() {
                    return FormulaValue::err("formula.invalid_arg", "MID count must be >= 0");
                }
                let Some(raw_len) = len.to_i64_trunc() else {
                    return FormulaValue::err("formula.invalid_arg", "MID count out of range");
                };
                let take_len = raw_len as usize;
                let skip = (start_1 - 1) as usize;
                FormulaValue::Text {
                    value: value.chars().skip(skip).take(take_len).collect(),
                }
            }
            _ => FormulaValue::err("formula.type_error", "MID requires (text, start, count)"),
        },
        "UPPER" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Text { value } => FormulaValue::Text {
                value: value.to_uppercase(),
            },
            _ => FormulaValue::err("formula.type_error", "UPPER requires text"),
        },
        "LOWER" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Text { value } => FormulaValue::Text {
                value: value.to_lowercase(),
            },
            _ => FormulaValue::err("formula.type_error", "LOWER requires text"),
        },
        "TRIM" => match &vals[0] {
            FormulaValue::Null => FormulaValue::Null,
            FormulaValue::Text { value } => FormulaValue::Text {
                value: value.trim().to_owned(),
            },
            _ => FormulaValue::err("formula.type_error", "TRIM requires text"),
        },
        "CONTAINS" => match (&vals[0], &vals[1]) {
            (FormulaValue::Null, _) | (_, FormulaValue::Null) => {
                FormulaValue::Bool { value: false }
            }
            (FormulaValue::Text { value: h }, FormulaValue::Text { value: n }) => {
                FormulaValue::Bool {
                    value: h.contains(n.as_str()),
                }
            }
            _ => FormulaValue::err("formula.type_error", "CONTAINS requires (text, text)"),
        },
        "REPLACE" => match (&vals[0], &vals[1], &vals[2]) {
            (FormulaValue::Null, _, _) => FormulaValue::Null,
            (
                FormulaValue::Text { value: src },
                FormulaValue::Text { value: old },
                FormulaValue::Text { value: new },
            ) => FormulaValue::Text {
                value: src.replace(old.as_str(), new.as_str()),
            },
            _ => FormulaValue::err("formula.type_error", "REPLACE requires (text, old, new)"),
        },
        // Date functions
        "TODAY" => FormulaValue::Date {
            epoch_days: ctx.today_epoch_days,
        },
        "NOW" => FormulaValue::DateTime {
            epoch_ms: ctx.now_epoch_ms,
        },
        "YEAR" | "MONTH" | "DAY" => {
            let Some(d) = extract_date(&vals[0]) else {
                return if matches!(vals[0], FormulaValue::Null) {
                    FormulaValue::Null
                } else {
                    FormulaValue::err("formula.type_error", "expected date value")
                };
            };
            let n = match name {
                "YEAR" => i64::from(d.year()),
                "MONTH" => i64::from(u8::from(d.month())),
                "DAY" => i64::from(d.day()),
                _ => unreachable!(),
            };
            FormulaValue::Number {
                value: Decimal128::from_i64(n),
            }
        }
        "DATE_ADD" => {
            if matches!(vals[0], FormulaValue::Null) {
                return FormulaValue::Null;
            }
            let Some(d) = extract_date(&vals[0]) else {
                return FormulaValue::err("formula.type_error", "DATE_ADD requires date");
            };
            let amount = match &vals[1] {
                FormulaValue::Number { value } => match value.to_i64_trunc() {
                    Some(v) => v,
                    None => {
                        return FormulaValue::err(
                            "formula.overflow",
                            "DATE_ADD amount out of range",
                        );
                    }
                },
                _ => {
                    return FormulaValue::err(
                        "formula.type_error",
                        "DATE_ADD amount must be integer",
                    );
                }
            };
            let unit = match &vals[2] {
                FormulaValue::Text { value } => value.to_ascii_lowercase(),
                _ => return FormulaValue::err("formula.type_error", "DATE_ADD unit must be text"),
            };
            match date_add(d, amount, &unit) {
                Some(new_d) => FormulaValue::Date {
                    epoch_days: date_to_epoch_days(new_d),
                },
                None => FormulaValue::err(
                    "formula.invalid_date_op",
                    "invalid DATE_ADD unit or overflow",
                ),
            }
        }
        "DATE_DIFF" => {
            if matches!(vals[0], FormulaValue::Null) || matches!(vals[1], FormulaValue::Null) {
                return FormulaValue::Null;
            }
            let (Some(d1), Some(d2)) = (extract_date(&vals[0]), extract_date(&vals[1])) else {
                return FormulaValue::err("formula.type_error", "DATE_DIFF requires dates");
            };
            let unit = match &vals[2] {
                FormulaValue::Text { value } => value.to_ascii_lowercase(),
                _ => return FormulaValue::err("formula.type_error", "DATE_DIFF unit must be text"),
            };
            let diff_days = date_to_epoch_days(d1) - date_to_epoch_days(d2);
            let val = match unit.as_str() {
                "day" | "days" => diff_days,
                "week" | "weeks" => diff_days / 7,
                "month" | "months" => {
                    (i64::from(d1.year()) - i64::from(d2.year())) * 12
                        + (i64::from(u8::from(d1.month())) - i64::from(u8::from(d2.month())))
                }
                "year" | "years" => i64::from(d1.year()) - i64::from(d2.year()),
                _ => {
                    return FormulaValue::err(
                        "formula.invalid_arg",
                        format!("unsupported DATE_DIFF unit '{unit}'"),
                    );
                }
            };
            FormulaValue::Number {
                value: Decimal128::from_i64(val),
            }
        }
        "FORMAT_DATE" => {
            if matches!(vals[0], FormulaValue::Null) {
                return FormulaValue::Null;
            }
            let Some(d) = extract_date(&vals[0]) else {
                return FormulaValue::err("formula.type_error", "FORMAT_DATE requires date");
            };
            let fmt = match &vals[1] {
                FormulaValue::Text { value } => value.as_str(),
                _ => {
                    return FormulaValue::err(
                        "formula.type_error",
                        "FORMAT_DATE pattern must be text",
                    );
                }
            };
            FormulaValue::Text {
                value: format_epoch_days(date_to_epoch_days(d), fmt),
            }
        }
        _ => FormulaValue::err(
            "formula.unknown_function",
            format!("unknown function {name}"),
        ),
    }
}

fn eval_relation_fn(name: &str, args: &[Expr], ctx: &mut EvalContext<'_>) -> FormulaValue {
    let Expr::FieldRef {
        field_uid: rel_uid, ..
    } = &args[0]
    else {
        return FormulaValue::err("formula.relation_arg_required", "relation field required");
    };
    if name == "REL_COUNT" {
        return ctx.relations.rel_count(rel_uid);
    }
    let Expr::Text {
        value: target_fuid, ..
    } = &args[1]
    else {
        return FormulaValue::err(
            "formula.target_field_literal_required",
            "target field UID string required",
        );
    };
    let looked = ctx.relations.rel_lookup(rel_uid, target_fuid);
    if looked.is_redacted() || looked.is_error() {
        return looked;
    }
    if name == "LOOKUP" {
        return looked;
    }
    let FormulaValue::List { items } = looked else {
        return FormulaValue::err(
            "formula.relation_error",
            "expected list from relation lookup",
        );
    };
    match name {
        "REL_SUM" => eval_sum_slice(&items),
        "REL_AVG" => {
            let non_null: Vec<FormulaValue> = items
                .into_iter()
                .filter(|v| !matches!(v, FormulaValue::Null))
                .collect();
            if non_null.is_empty() {
                return FormulaValue::Null;
            }
            let count = Decimal128::from_i64(non_null.len() as i64);
            let sum = eval_sum_slice(&non_null);
            if sum.is_error() || sum.is_redacted() {
                return sum;
            }
            eval_div(sum, FormulaValue::Number { value: count })
        }
        "REL_MIN" | "REL_MAX" => {
            let want_min = name == "REL_MIN";
            let mut best: Option<FormulaValue> = None;
            for item in items {
                if item.is_redacted() || item.is_error() {
                    return item;
                }
                if matches!(item, FormulaValue::Null) {
                    continue;
                }
                match &best {
                    None => best = Some(item),
                    Some(cur) => {
                        let cmp_op = if want_min { BinaryOp::Lt } else { BinaryOp::Gt };
                        match eval_ord(&cmp_op, &item, cur) {
                            FormulaValue::Bool { value: true } => best = Some(item),
                            FormulaValue::Error { code, detail } => {
                                return FormulaValue::Error { code, detail };
                            }
                            _ => {}
                        }
                    }
                }
            }
            best.unwrap_or(FormulaValue::Null)
        }
        _ => unreachable!(),
    }
}

fn eval_sum_slice(items: &[FormulaValue]) -> FormulaValue {
    match eval_sum_slice_opt(items) {
        Ok(Some(v)) => v,
        Ok(None) => FormulaValue::Number {
            value: Decimal128::zero(),
        },
        Err(err_or_redacted) => err_or_redacted,
    }
}

fn eval_sum_slice_opt(items: &[FormulaValue]) -> Result<Option<FormulaValue>, FormulaValue> {
    let mut acc: Option<FormulaValue> = None;
    for item in items {
        if item.is_redacted() || item.is_error() {
            return Err(item.clone());
        }
        match item {
            FormulaValue::Null => continue,
            FormulaValue::List { items: nested } => {
                if let Some(sub) = eval_sum_slice_opt(nested)? {
                    acc = Some(match acc {
                        None => sub,
                        Some(prev) => {
                            let next = eval_add(prev, sub);
                            if next.is_error() || next.is_redacted() {
                                return Err(next);
                            }
                            next
                        }
                    });
                }
            }
            FormulaValue::Number { .. } | FormulaValue::Currency { .. } => {
                acc = Some(match acc {
                    None => item.clone(),
                    Some(prev) => {
                        let next = eval_add(prev, item.clone());
                        if next.is_error() || next.is_redacted() {
                            return Err(next);
                        }
                        next
                    }
                });
            }
            _ => {
                return Err(FormulaValue::err(
                    "formula.type_error",
                    "SUM requires numeric or currency values",
                ));
            }
        }
    }
    Ok(acc)
}

// ============================================================================
// Date Helpers (Timezone-independent calendar days)
// ============================================================================

pub fn parse_iso_date(s: &str) -> Option<Date> {
    let mut parts = s.trim().split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u8 = parts.next()?.parse().ok()?;
    let d: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let month = Month::try_from(m).ok()?;
    Date::from_calendar_date(y, month, d).ok()
}

pub fn date_to_epoch_days(d: Date) -> i64 {
    let epoch = Date::from_calendar_date(1970, Month::January, 1).unwrap();
    (d - epoch).whole_days()
}

fn epoch_days_to_date(days: i64) -> Option<Date> {
    let epoch = Date::from_calendar_date(1970, Month::January, 1).ok()?;
    epoch.checked_add(time::Duration::days(days))
}

fn extract_date(v: &FormulaValue) -> Option<Date> {
    match v {
        FormulaValue::Date { epoch_days } => epoch_days_to_date(*epoch_days),
        FormulaValue::DateTime { epoch_ms } => {
            let dt = OffsetDateTime::from_unix_timestamp_nanos(i128::from(*epoch_ms) * 1_000_000)
                .ok()?;
            Some(dt.date())
        }
        FormulaValue::Text { value } => parse_iso_date(value).or_else(|| {
            OffsetDateTime::parse(value.trim(), &Rfc3339)
                .ok()
                .map(|dt| dt.date())
        }),
        _ => None,
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

fn date_add(d: Date, amount: i64, unit: &str) -> Option<Date> {
    match unit {
        "day" | "days" => d.checked_add(time::Duration::days(amount)),
        "week" | "weeks" => d.checked_add(time::Duration::days(amount.checked_mul(7)?)),
        "month" | "months" => {
            let total_months =
                i64::from(d.year()) * 12 + i64::from(u8::from(d.month()) - 1) + amount;
            let new_year = i32::try_from(total_months.div_euclid(12)).ok()?;
            let new_month_u8 = (total_months.rem_euclid(12) + 1) as u8;
            let clamped_day = d.day().min(days_in_month(new_year, new_month_u8));
            Date::from_calendar_date(new_year, Month::try_from(new_month_u8).ok()?, clamped_day)
                .ok()
        }
        "year" | "years" => date_add(d, amount.checked_mul(12)?, "month"),
        _ => None,
    }
}

fn format_epoch_days(epoch_days: i64, pattern: &str) -> String {
    let Some(d) = epoch_days_to_date(epoch_days) else {
        return String::new();
    };
    let yyyy = format!("{:04}", d.year());
    let mm = format!("{:02}", u8::from(d.month()));
    let dd = format!("{:02}", d.day());
    pattern
        .replace("YYYY", &yyyy)
        .replace("MM", &mm)
        .replace("DD", &dd)
}

fn format_epoch_ms_rfc3339(epoch_ms: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(epoch_ms) * 1_000_000)
        .ok()
        .and_then(|dt| dt.replace_nanosecond(0).ok())
        .and_then(|dt| dt.format(&Rfc3339).ok())
        .unwrap_or_else(|| epoch_ms.to_string())
}

// ============================================================================
// T079: Incremental Recalculation, Monotonic `recalc_seq`, Failure Recovery,
//       T064 Dependency Registry & Sensitive Column Protection
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitOutcome {
    Committed { recalc_seq: i64 },
    RejectedStaleSeq { incoming_seq: i64, current_seq: i64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputedCellView {
    pub field_uid: String,
    pub record_uid: String,
    pub recalc_seq: i64,
    pub status: String, // "fresh" | "stale" | "error" | "redacted"
    pub value: Value,
    pub value_type: String,
    pub currency_code: Option<String>,
    pub last_valid_value: Option<Value>,
    pub last_valid_at_ms: Option<i64>,
    pub error_code: String,
    pub error_detail: String,
    pub computed_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDependencyItem {
    pub consumer_kind: String,
    pub consumer_uid: String,
    pub consumer_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDeleteImpact {
    pub field_uid: String,
    pub has_dependents: bool,
    pub dependents: Vec<FieldDependencyItem>,
}

/// Allocate a strictly monotonic recalculation sequence number for a project.
pub fn allocate_recalc_seq(conn: &Connection, project_id: i64) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO tbl_recalc_seq (project_id, last_seq) VALUES (?1, 1)
         ON CONFLICT(project_id) DO UPDATE SET last_seq = last_seq + 1",
        [project_id],
    )?;
    conn.query_row(
        "SELECT last_seq FROM tbl_recalc_seq WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )
}

/// T079: Compute topological recalculation order of all downstream fields impacted when
/// `changed_field_uids` are mutated.
pub fn topological_downstream_fields(
    changed_field_uids: &[String],
    dep_edges: &[(String, String)], // (consumer_field_uid, dependency_field_uid)
) -> Vec<String> {
    // Build reverse map: dependency -> consumers
    let mut rev: HashMap<String, Vec<String>> = HashMap::new();
    for (consumer, dep) in dep_edges {
        rev.entry(dep.clone()).or_default().push(consumer.clone());
    }

    // BFS to find all affected downstream consumers
    let mut affected: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    for src in changed_field_uids {
        if let Some(consumers) = rev.get(src) {
            for c in consumers {
                if affected.insert(c.clone()) {
                    queue.push_back(c.clone());
                }
            }
        }
    }
    while let Some(curr) = queue.pop_front() {
        if let Some(consumers) = rev.get(&curr) {
            for c in consumers {
                if affected.insert(c.clone()) {
                    queue.push_back(c.clone());
                }
            }
        }
    }

    // Kahn's topological sort over `affected`
    let mut in_degree: HashMap<String, usize> = affected.iter().map(|n| (n.clone(), 0)).collect();
    for (consumer, dep) in dep_edges {
        if affected.contains(consumer) && affected.contains(dep) {
            *in_degree.entry(consumer.clone()).or_insert(0) += 1;
        }
    }
    let mut ready: VecDeque<String> = in_degree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(n, _)| n.clone())
        .collect();
    let mut ordered = Vec::with_capacity(affected.len());
    while let Some(node) = ready.pop_front() {
        ordered.push(node.clone());
        if let Some(consumers) = rev.get(&node) {
            for c in consumers {
                if let Some(deg) = in_degree.get_mut(c) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.push_back(c.clone());
                    }
                }
            }
        }
    }
    ordered
}

/// T079: Mark cached cells stale while preserving `last_valid_value_json` & `last_valid_at_ms`.
pub fn mark_computed_cells_stale(
    conn: &Connection,
    field_id: i64,
    record_ids: &[i64],
) -> rusqlite::Result<usize> {
    let mut count = 0usize;
    for &rid in record_ids {
        count += conn.execute(
            "UPDATE tbl_computed_cache
             SET status = 'stale'
             WHERE field_id = ?1 AND record_id = ?2 AND status = 'fresh'",
            params![field_id, rid],
        )?;
    }
    Ok(count)
}

/// T079: Commit a recalculation result guarded by monotonic `recalc_seq`.
/// - If an existing row has `recalc_seq >= incoming_seq`, the commit is REJECTED (`RejectedStaleSeq`)
///   so out-of-order stale calculations NEVER overwrite newer results!
/// - If `result` is `FormulaValue::Error`, sets `status = 'error'`, records `error_code`/`error_detail`,
///   and **PRESERVES** `last_valid_value_json`, `last_valid_at_ms`, and `last_valid_seq` untouched!
/// - If `result` succeeds, sets `status = 'fresh'` and updates both current value AND `last_valid_*`.
pub fn commit_computed_result(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    field_id: i64,
    field_uid: &str,
    record_id: i64,
    record_uid: &str,
    recalc_seq: i64,
    result: &FormulaValue,
    depends_on_sensitive: bool,
    now_ms: i64,
) -> rusqlite::Result<CommitOutcome> {
    let existing_seq: Option<i64> = conn
        .query_row(
            "SELECT recalc_seq FROM tbl_computed_cache WHERE field_id = ?1 AND record_id = ?2",
            params![field_id, record_id],
            |r| r.get(0),
        )
        .optional()?;

    if let Some(curr) = existing_seq
        && recalc_seq <= curr
    {
        return Ok(CommitOutcome::RejectedStaleSeq {
            incoming_seq: recalc_seq,
            current_seq: curr,
        });
    }

    let sens_int = if depends_on_sensitive { 1 } else { 0 };

    match result {
        FormulaValue::Error { code, detail } => {
            if existing_seq.is_some() {
                // Preserve last_valid_value_json / last_valid_at_ms / last_valid_seq intact!
                conn.execute(
                    "UPDATE tbl_computed_cache
                     SET recalc_seq = ?1,
                         status = 'error',
                         error_code = ?2,
                         error_detail = ?3,
                         depends_on_sensitive = ?4,
                         computed_at_ms = ?5
                     WHERE field_id = ?6 AND record_id = ?7 AND recalc_seq < ?1",
                    params![
                        recalc_seq, code, detail, sens_int, now_ms, field_id, record_id
                    ],
                )?;
            } else {
                conn.execute(
                    "INSERT INTO tbl_computed_cache
                        (project_id, table_id, field_id, field_uid, record_id, record_uid,
                         recalc_seq, status, value_json, value_type, currency_code,
                         last_valid_value_json, last_valid_type, last_valid_currency_code,
                         last_valid_at_ms, last_valid_seq, error_code, error_detail,
                         depends_on_sensitive, computed_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'error', 'null', 'error', NULL,
                             NULL, NULL, NULL, NULL, NULL, ?8, ?9, ?10, ?11)",
                    params![
                        project_id, table_id, field_id, field_uid, record_id, record_uid,
                        recalc_seq, code, detail, sens_int, now_ms,
                    ],
                )?;
            }
        }
        _ => {
            let val_json = result.to_json_value().to_string();
            let val_type = result.type_tag();
            let currency = match result {
                FormulaValue::Currency { currency, .. } => Some(currency.as_str()),
                _ => None,
            };
            conn.execute(
                "INSERT INTO tbl_computed_cache
                    (project_id, table_id, field_id, field_uid, record_id, record_uid,
                     recalc_seq, status, value_json, value_type, currency_code,
                     last_valid_value_json, last_valid_type, last_valid_currency_code,
                     last_valid_at_ms, last_valid_seq, error_code, error_detail,
                     depends_on_sensitive, computed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'fresh', ?8, ?9, ?10,
                         ?8, ?9, ?10, ?11, ?7, '', '', ?12, ?11)
                 ON CONFLICT(field_id, record_id) DO UPDATE SET
                     recalc_seq = excluded.recalc_seq,
                     status = 'fresh',
                     value_json = excluded.value_json,
                     value_type = excluded.value_type,
                     currency_code = excluded.currency_code,
                     last_valid_value_json = excluded.last_valid_value_json,
                     last_valid_type = excluded.last_valid_type,
                     last_valid_currency_code = excluded.last_valid_currency_code,
                     last_valid_at_ms = excluded.last_valid_at_ms,
                     last_valid_seq = excluded.last_valid_seq,
                     error_code = '',
                     error_detail = '',
                     depends_on_sensitive = excluded.depends_on_sensitive,
                     computed_at_ms = excluded.computed_at_ms
                 WHERE tbl_computed_cache.recalc_seq < excluded.recalc_seq",
                params![
                    project_id, table_id, field_id, field_uid, record_id, record_uid, recalc_seq,
                    val_json, val_type, currency, now_ms, sens_int,
                ],
            )?;
        }
    }

    Ok(CommitOutcome::Committed { recalc_seq })
}

/// T079: Read a computed cell for a viewer, enforcing sensitive-column non-leakage.
/// If `depends_on_sensitive == 1` and the viewer is NOT authorized to read/export/model-send
/// all sensitive upstream dependencies, returns `status = "redacted"` with `Null` values!
pub fn read_computed_cell_guarded(
    conn: &Connection,
    field_id: i64,
    record_id: i64,
    viewer_can_read_sensitive_deps: bool,
) -> rusqlite::Result<Option<ComputedCellView>> {
    let row = conn
        .query_row(
            "SELECT field_uid, record_uid, recalc_seq, status, value_json, value_type,
                    currency_code, last_valid_value_json, last_valid_at_ms,
                    error_code, error_detail, depends_on_sensitive, computed_at_ms
             FROM tbl_computed_cache
             WHERE field_id = ?1 AND record_id = ?2",
            params![field_id, record_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, i64>(11)? != 0,
                    r.get::<_, i64>(12)?,
                ))
            },
        )
        .optional()?;

    let Some((
        field_uid,
        record_uid,
        recalc_seq,
        status,
        value_json,
        value_type,
        currency_code,
        last_valid_json,
        last_valid_at_ms,
        error_code,
        error_detail,
        depends_on_sensitive,
        computed_at_ms,
    )) = row
    else {
        return Ok(None);
    };

    if depends_on_sensitive && !viewer_can_read_sensitive_deps {
        return Ok(Some(ComputedCellView {
            field_uid,
            record_uid,
            recalc_seq,
            status: "redacted".to_owned(),
            value: Value::Null,
            value_type: "redacted".to_owned(),
            currency_code: None,
            last_valid_value: None,
            last_valid_at_ms: None,
            error_code: "sensitive_dependency_restricted".to_owned(),
            error_detail: String::new(),
            computed_at_ms,
        }));
    }

    Ok(Some(ComputedCellView {
        field_uid,
        record_uid,
        recalc_seq,
        status,
        value: serde_json::from_str(&value_json).unwrap_or(Value::Null),
        value_type,
        currency_code,
        last_valid_value: last_valid_json.and_then(|s| serde_json::from_str(&s).ok()),
        last_valid_at_ms,
        error_code,
        error_detail,
        computed_at_ms,
    }))
}

/// Helper to check whether a viewer context satisfies a sensitive field policy.
pub fn viewer_satisfies_policy(
    is_agent: bool,
    channel: Channel,
    mode: OperationMode,
    policy: &FieldPolicy,
) -> bool {
    if is_agent && !policy.visible_to_agent {
        return false;
    }
    if channel == Channel::AiModelOutbound && !policy.can_send_to_model {
        return false;
    }
    match mode {
        OperationMode::Read => policy.can_read,
        OperationMode::Edit => policy.can_read && policy.can_edit,
        OperationMode::Export => policy.can_read && policy.can_export,
        OperationMode::OutboundModel => policy.can_read && policy.can_send_to_model,
    }
}

/// T079 + T064: Sync a formula field's dependencies into BOTH V036 `tbl_formula_deps` AND V033
/// `tbl_field_dependencies` (with optional `via_relation_field_id` for cross-table formula refs)
/// so field deletion previews and cross-table cycle detection stay 100% consistent.
pub fn register_formula_dependencies_with_relations(
    conn: &Connection,
    project_id: i64,
    consumer_table_id: i64,
    consumer_field_id: i64,
    consumer_field_uid: &str,
    consumer_label: &str,
    dependency_fields: &[(i64, i64, String, Option<i64>)], // (dep_table_id, dep_field_id, dep_field_uid, via_relation_field_id)
    now_ms: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM tbl_formula_deps WHERE consumer_field_id = ?1 AND dep_kind = 'formula'",
        [consumer_field_id],
    )?;
    if let Err(crate::tables::TableError::Sql(e)) =
        unregister_consumer_dependencies(conn, "formula", consumer_field_uid)
    {
        return Err(e);
    }

    for (dep_table_id, dep_field_id, dep_field_uid, via_rel_id) in dependency_fields {
        conn.execute(
            "INSERT INTO tbl_formula_deps
                (project_id, consumer_table_id, consumer_field_id, consumer_field_uid,
                 dependency_table_id, dependency_field_id, dependency_field_uid,
                 dep_kind, via_relation_field_id, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'formula', ?8, ?9)
             ON CONFLICT(consumer_field_id, dependency_field_id, dep_kind)
             DO UPDATE SET dependency_field_uid = excluded.dependency_field_uid,
                           via_relation_field_id = excluded.via_relation_field_id",
            params![
                project_id,
                consumer_table_id,
                consumer_field_id,
                consumer_field_uid,
                dep_table_id,
                dep_field_id,
                dep_field_uid,
                via_rel_id,
                now_ms,
            ],
        )?;
        let detail = json!({
            "consumer_field_uid": consumer_field_uid,
            "via_relation_field_id": via_rel_id,
        });
        if let Err(crate::tables::TableError::Sql(e)) = register_field_dependency(
            conn,
            *dep_table_id,
            dep_field_uid,
            "formula",
            consumer_field_uid,
            consumer_label,
            &detail,
            now_ms,
        ) {
            return Err(e);
        }
    }
    Ok(())
}

/// T079 + T064: Sync a formula field's dependencies into BOTH `tbl_formula_deps` AND T064's
/// V033 `tbl_field_dependencies` so field deletion previews accurately list all impacted formulas.
pub fn register_formula_dependencies(
    conn: &Connection,
    project_id: i64,
    consumer_table_id: i64,
    consumer_field_id: i64,
    consumer_field_uid: &str,
    consumer_label: &str,
    dependency_fields: &[(i64, i64, String)], // (dep_table_id, dep_field_id, dep_field_uid)
    now_ms: i64,
) -> rusqlite::Result<()> {
    let expanded: Vec<(i64, i64, String, Option<i64>)> = dependency_fields
        .iter()
        .map(|(tid, fid, fuid)| (*tid, *fid, fuid.clone(), None))
        .collect();
    register_formula_dependencies_with_relations(
        conn,
        project_id,
        consumer_table_id,
        consumer_field_id,
        consumer_field_uid,
        consumer_label,
        &expanded,
        now_ms,
    )
}

/// T079 + T064: Query all registered dependents (formulas, lookups, rollups, relations, views, etc.)
/// from V033 `tbl_field_dependencies` before deleting a field so UI can present impact and offer
/// Replace or Cancel.
pub fn check_field_delete_impact(
    conn: &Connection,
    field_id: i64,
    field_uid: &str,
) -> rusqlite::Result<FieldDeleteImpact> {
    let field_meta: Option<(i64, String)> = conn
        .query_row(
            "SELECT table_id, field_uid FROM tbl_fields WHERE id = ?1",
            [field_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let dependents = if let Some((table_id, actual_uid)) = field_meta {
        let mut stmt = conn.prepare(
            "SELECT consumer_kind, consumer_uid, consumer_name
             FROM tbl_field_dependencies
             WHERE table_id = ?1 AND field_uid = ?2
             ORDER BY consumer_kind ASC, consumer_uid ASC",
        )?;
        let rows = stmt
            .query_map(params![table_id, actual_uid], |r| {
                Ok(FieldDependencyItem {
                    consumer_kind: r.get(0)?,
                    consumer_uid: r.get(1)?,
                    consumer_label: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    } else {
        let mut stmt = conn.prepare(
            "SELECT consumer_kind, consumer_uid, consumer_name
             FROM tbl_field_dependencies
             WHERE field_uid = ?1
             ORDER BY consumer_kind ASC, consumer_uid ASC",
        )?;
        let rows = stmt
            .query_map([field_uid], |r| {
                Ok(FieldDependencyItem {
                    consumer_kind: r.get(0)?,
                    consumer_uid: r.get(1)?,
                    consumer_label: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    Ok(FieldDeleteImpact {
        field_uid: field_uid.to_owned(),
        has_dependents: !dependents.is_empty(),
        dependents,
    })
}

/// T079 + T064: Rewrite `{old_field_uid}` -> `{new_field_uid}` inside an AST when user chooses
/// "Replace field reference" prior to field deletion.
pub fn replace_field_in_ast(expr: &Expr, old_uid: &str, new_uid: &str) -> Expr {
    match expr {
        Expr::FieldRef { field_uid, span } => Expr::FieldRef {
            field_uid: if field_uid == old_uid {
                new_uid.to_owned()
            } else {
                field_uid.clone()
            },
            span: *span,
        },
        Expr::Unary { op, expr, span } => Expr::Unary {
            op: op.clone(),
            expr: Box::new(replace_field_in_ast(expr, old_uid, new_uid)),
            span: *span,
        },
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => Expr::Binary {
            op: op.clone(),
            left: Box::new(replace_field_in_ast(left, old_uid, new_uid)),
            right: Box::new(replace_field_in_ast(right, old_uid, new_uid)),
            span: *span,
        },
        Expr::Call { name, args, span } => {
            let is_rel_target_fn = matches!(
                name.as_str(),
                "REL_SUM" | "REL_AVG" | "REL_MIN" | "REL_MAX" | "LOOKUP"
            );
            let new_args = args
                .iter()
                .enumerate()
                .map(|(idx, a)| {
                    if is_rel_target_fn
                        && idx == 1
                        && let Expr::Text { value, span: tspan } = a
                        && value == old_uid
                    {
                        Expr::Text {
                            value: new_uid.to_owned(),
                            span: *tspan,
                        }
                    } else {
                        replace_field_in_ast(a, old_uid, new_uid)
                    }
                })
                .collect();
            Expr::Call {
                name: name.clone(),
                args: new_args,
                span: *span,
            }
        }
        other => other.clone(),
    }
}

// ============================================================================
// T077: Formula Service, REST DTOs & Live Preview Adapter
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaErrorDetail {
    pub code: String,
    pub line: usize,
    pub col: usize,
    pub message_zh: String,
    pub message_en: String,
}

impl FormulaErrorDetail {
    pub fn from_diagnostic(diag: &FormulaDiagnostic) -> Self {
        let (line, col) = diag.span.map(|s| (s.line, s.col)).unwrap_or((1, 1));
        Self {
            code: diag.code.clone(),
            line,
            col,
            message_zh: diag.message_zh.clone(),
            message_en: diag.message_en.clone(),
        }
    }

    pub fn from_cycle(cycle: &CycleReport) -> Self {
        Self {
            code: "formula.cycle_detected".to_owned(),
            line: 1,
            col: 1,
            message_zh: format!("检测到循环引用：{}", cycle.cycle_path_display),
            message_en: format!("Circular dependency detected: {}", cycle.cycle_path_display),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaDependencyDto {
    pub field_uid: String,
    pub table_uid: String,
    pub field_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaValidateResponse {
    pub valid: bool,
    pub canonical_expression: Option<String>,
    pub display_expression: Option<String>,
    pub inferred_type: Option<String>,
    pub dependencies: Vec<FormulaDependencyDto>,
    pub error: Option<FormulaErrorDetail>,
    pub cycle_path: Option<Vec<String>>,
    pub cycle_path_display: Option<String>,
    pub preview: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaDefDto {
    pub field_uid: String,
    pub canonical_expression: String,
    pub display_expression: String,
    pub return_type: String,
    pub ast_json: String,
    pub dependencies: Vec<FormulaDependencyDto>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaUnprocessableError {
    pub code: String,
    pub message: String,
    pub error: FormulaErrorDetail,
    pub cycle_path: Option<Vec<String>>,
    pub cycle_path_display: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecalcFormulasResponse {
    pub mode: String, // "recalc" | "mark_stale"
    pub recalc_seq: i64,
    pub affected_field_uids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_cells: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marked_cells: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordComputedStateResponse {
    pub table_uid: String,
    pub record_uid: String,
    pub computed_meta: HashMap<String, ComputedCellMetaDto>,
}

#[derive(Debug, thiserror::Error)]
pub enum FormulaError {
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("unprocessable formula: {}", .0.message)]
    Unprocessable(Box<FormulaUnprocessableError>),
}

#[derive(Debug, Clone)]
struct ResolvedTableFieldMeta {
    field_id: i64,
    field_uid: String,
    table_id: i64,
    table_uid: String,
    name: String,
    field_type: String,
    currency_code: Option<String>,
    is_sensitive: bool,
}

struct RelationTargetMeta {
    relation_field_id: i64,
    target_fields: HashMap<String, ResolvedTableFieldMeta>,
}

struct LoadedTableFormulaContext {
    schema: Vec<FieldSchemaRef>,
    current_field_names: HashMap<String, String>,
    local_fields_by_uid: HashMap<String, ResolvedTableFieldMeta>,
    relation_targets_by_rel_uid: HashMap<String, RelationTargetMeta>,
}

fn now_ms_utc() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn resolve_project_id(conn: &Connection, project_uid: &str) -> Result<i64, FormulaError> {
    conn.query_row(
        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
        [project_uid],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| FormulaError::NotFound("project.not_found".to_owned()))
}

fn resolve_table_id(
    conn: &Connection,
    project_id: i64,
    table_uid: &str,
) -> Result<(i64, String), FormulaError> {
    conn.query_row(
        "SELECT id, name FROM tbl_tables
         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
        params![project_id, table_uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| FormulaError::NotFound("table.not_found".to_owned()))
}

fn load_active_fields_for_table_meta(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
) -> Result<Vec<ResolvedTableFieldMeta>, FormulaError> {
    let mut stmt = conn.prepare(
        "SELECT id, field_uid, name, field_type, config_json
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (field_id, field_uid, name, field_type, cfg_json) in rows {
        let cfg: Value =
            serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
        let currency_code = cfg
            .get("currency")
            .or_else(|| cfg.get("default_currency"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let is_sensitive = is_field_config_sensitive(&cfg);
        out.push(ResolvedTableFieldMeta {
            field_id,
            field_uid,
            table_id,
            table_uid: table_uid.to_owned(),
            name,
            field_type,
            currency_code,
            is_sensitive,
        });
    }
    Ok(out)
}

fn load_table_formula_context(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
) -> Result<LoadedTableFormulaContext, FormulaError> {
    let local_fields = load_active_fields_for_table_meta(conn, table_id, table_uid)?;
    let mut current_field_names = HashMap::with_capacity(local_fields.len());
    let mut local_fields_by_uid = HashMap::with_capacity(local_fields.len());
    let mut relation_targets_by_rel_uid: HashMap<String, RelationTargetMeta> = HashMap::new();

    // Load active relation definitions originating from this table.
    let rel_rows: Vec<(i64, String, i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT d.relation_field_id, d.relation_field_uid, d.target_table_id, tt.table_uid
             FROM tbl_relation_defs d
             JOIN tbl_tables tt ON tt.id = d.target_table_id AND tt.deleted_at_ms IS NULL
             WHERE d.project_id = ?1 AND d.source_table_id = ?2",
        )?;
        let rows = stmt
            .query_map(params![project_id, table_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    for (rel_field_id, rel_field_uid, tgt_table_id, tgt_table_uid) in rel_rows {
        let tgt_fields = load_active_fields_for_table_meta(conn, tgt_table_id, &tgt_table_uid)?;
        let tgt_map: HashMap<String, ResolvedTableFieldMeta> = tgt_fields
            .into_iter()
            .map(|f| (f.field_uid.clone(), f))
            .collect();
        relation_targets_by_rel_uid.insert(
            rel_field_uid,
            RelationTargetMeta {
                relation_field_id: rel_field_id,
                target_fields: tgt_map,
            },
        );
    }

    let mut schema = Vec::with_capacity(local_fields.len());
    for f in local_fields {
        current_field_names.insert(f.field_uid.clone(), f.name.clone());
        let target_table_fields = if f.field_type == "relation" {
            relation_targets_by_rel_uid
                .get(&f.field_uid)
                .map(|rel_meta| {
                    rel_meta
                        .target_fields
                        .iter()
                        .map(|(uid, tf)| {
                            (
                                uid.clone(),
                                (tf.name.clone(), tf.field_type.clone(), tf.is_sensitive),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        schema.push(FieldSchemaRef {
            field_uid: f.field_uid.clone(),
            name: f.name.clone(),
            field_type: f.field_type.clone(),
            is_sensitive: f.is_sensitive,
            currency_code: f.currency_code.clone(),
            target_table_fields,
        });
        local_fields_by_uid.insert(f.field_uid.clone(), f);
    }

    Ok(LoadedTableFormulaContext {
        schema,
        current_field_names,
        local_fields_by_uid,
        relation_targets_by_rel_uid,
    })
}

fn load_project_dependency_graph_and_labels(
    conn: &Connection,
    project_id: i64,
) -> Result<(HashMap<String, Vec<String>>, HashMap<String, String>), FormulaError> {
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT d.consumer_field_uid, d.dependency_field_uid
             FROM tbl_formula_deps d
             JOIN tbl_fields cf ON cf.id = d.consumer_field_id AND cf.deleted_at_ms IS NULL
             JOIN tbl_fields df ON df.id = d.dependency_field_id AND df.deleted_at_ms IS NULL
             JOIN tbl_tables ct ON ct.id = d.consumer_table_id AND ct.deleted_at_ms IS NULL
             JOIN tbl_tables dt ON dt.id = d.dependency_table_id AND dt.deleted_at_ms IS NULL
             WHERE d.project_id = ?1
             ORDER BY d.id ASC",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (consumer, dep) = row?;
            let list = graph.entry(consumer).or_default();
            if !list.contains(&dep) {
                list.push(dep);
            }
        }
    }

    let mut labels: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.field_uid, t.name, f.name
             FROM tbl_fields f
             JOIN tbl_tables t ON t.id = f.table_id
             WHERE t.project_id = ?1
               AND t.deleted_at_ms IS NULL
               AND f.deleted_at_ms IS NULL",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (fuid, tname, fname) = row?;
            labels.insert(fuid, format!("{tname}.{fname}"));
        }
    }

    Ok((graph, labels))
}

struct ResolvedFormulaDeps {
    db_deps: Vec<(i64, i64, String, Option<i64>)>,
    dto_deps: Vec<FormulaDependencyDto>,
    dep_uids_for_cycle: Vec<String>,
}

fn resolve_compiled_dependencies(
    compiled: &CompiledFormula,
    ctx: &LoadedTableFormulaContext,
) -> ResolvedFormulaDeps {
    let mut db_deps: Vec<(i64, i64, String, Option<i64>)> = Vec::new();
    let mut dto_deps: Vec<FormulaDependencyDto> = Vec::new();
    let mut dep_uids_for_cycle: Vec<String> = Vec::new();
    let mut seen_uids: HashSet<String> = HashSet::new();

    for fuid in &compiled.referenced_field_uids {
        if let Some(meta) = ctx.local_fields_by_uid.get(fuid)
            && seen_uids.insert(fuid.clone())
        {
            db_deps.push((meta.table_id, meta.field_id, meta.field_uid.clone(), None));
            dto_deps.push(FormulaDependencyDto {
                field_uid: meta.field_uid.clone(),
                table_uid: meta.table_uid.clone(),
                field_name: meta.name.clone(),
            });
            dep_uids_for_cycle.push(meta.field_uid.clone());
        }
    }

    for (rel_uid, tgt_fuid) in &compiled.cross_table_refs {
        if let Some(rel_meta) = ctx.relation_targets_by_rel_uid.get(rel_uid)
            && let Some(meta) = rel_meta.target_fields.get(tgt_fuid)
            && seen_uids.insert(meta.field_uid.clone())
        {
            db_deps.push((
                meta.table_id,
                meta.field_id,
                meta.field_uid.clone(),
                Some(rel_meta.relation_field_id),
            ));
            dto_deps.push(FormulaDependencyDto {
                field_uid: meta.field_uid.clone(),
                table_uid: meta.table_uid.clone(),
                field_name: meta.name.clone(),
            });
            dep_uids_for_cycle.push(meta.field_uid.clone());
        }
    }

    dto_deps.sort_by(|a, b| a.field_uid.cmp(&b.field_uid));
    ResolvedFormulaDeps {
        db_deps,
        dto_deps,
        dep_uids_for_cycle,
    }
}

fn json_cell_to_formula_value(
    val: &Value,
    field_type: &str,
    default_currency: Option<&str>,
) -> FormulaValue {
    if val.is_null() {
        return FormulaValue::Null;
    }
    if let Value::Object(map) = val {
        if map.get("__redacted").and_then(Value::as_bool) == Some(true)
            || map.get("redacted").and_then(Value::as_bool) == Some(true)
        {
            return FormulaValue::Redacted;
        }
        if map.get("__error").and_then(Value::as_bool) == Some(true) {
            let code = map
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("table.derived.error")
                .to_owned();
            let detail = map
                .get("message")
                .or_else(|| map.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("upstream derived field error")
                .to_owned();
            return FormulaValue::Error { code, detail };
        }
    }
    match field_type {
        "integer" | "decimal" | "percent" | "duration" => match val {
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => Decimal128::parse(s)
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            _ => FormulaValue::Null,
        },
        "auto_number" => match val {
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => Decimal128::parse(s)
                .map(|value| FormulaValue::Number { value })
                .unwrap_or_else(|| FormulaValue::Text { value: s.clone() }),
            _ => FormulaValue::Null,
        },
        "currency" => match val {
            Value::Object(map) => {
                let amt_str = match map.get("amount") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => return FormulaValue::Null,
                };
                let Some(amount) = Decimal128::parse(&amt_str) else {
                    return FormulaValue::Null;
                };
                let currency = map
                    .get("currency")
                    .and_then(Value::as_str)
                    .or(default_currency)
                    .unwrap_or("USD")
                    .to_owned();
                FormulaValue::Currency { amount, currency }
            }
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|amount| FormulaValue::Currency {
                    amount,
                    currency: default_currency.unwrap_or("USD").to_owned(),
                })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => Decimal128::parse(s)
                .map(|amount| FormulaValue::Currency {
                    amount,
                    currency: default_currency.unwrap_or("USD").to_owned(),
                })
                .unwrap_or(FormulaValue::Null),
            _ => FormulaValue::Null,
        },
        "checkbox" => match val {
            Value::Bool(b) => FormulaValue::Bool { value: *b },
            _ => FormulaValue::Null,
        },
        "date" => val
            .as_str()
            .and_then(parse_iso_date)
            .map(|d| FormulaValue::Date {
                epoch_days: date_to_epoch_days(d),
            })
            .unwrap_or(FormulaValue::Null),
        "datetime" | "created_at" | "updated_at" => val
            .as_str()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .map(|dt| FormulaValue::DateTime {
                epoch_ms: (dt.unix_timestamp_nanos() / 1_000_000) as i64,
            })
            .unwrap_or(FormulaValue::Null),
        "text" | "url" | "email" | "phone" | "status" | "single_select" => match val {
            Value::String(s) => FormulaValue::Text { value: s.clone() },
            other => FormulaValue::Text {
                value: other.to_string(),
            },
        },
        "multi_select" => match val {
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "text", None))
                    .collect(),
            },
            _ => FormulaValue::Null,
        },
        "lookup" => match val {
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "any", default_currency))
                    .collect(),
            },
            _ => FormulaValue::Null,
        },
        "rollup" => match val {
            Value::Bool(b) => FormulaValue::Bool { value: *b },
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::Object(_) if val.get("amount").is_some() && val.get("currency").is_some() => {
                json_cell_to_formula_value(val, "currency", default_currency)
            }
            Value::String(s) => {
                if let Some(value) = Decimal128::parse(s) {
                    FormulaValue::Number { value }
                } else if let Some(d) = parse_iso_date(s) {
                    FormulaValue::Date {
                        epoch_days: date_to_epoch_days(d),
                    }
                } else if let Ok(dt) = OffsetDateTime::parse(s, &Rfc3339) {
                    FormulaValue::DateTime {
                        epoch_ms: (dt.unix_timestamp_nanos() / 1_000_000) as i64,
                    }
                } else {
                    FormulaValue::Text { value: s.clone() }
                }
            }
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "any", default_currency))
                    .collect(),
            },
            _ => FormulaValue::Null,
        },
        _ => match val {
            Value::Bool(b) => FormulaValue::Bool { value: *b },
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => FormulaValue::Text { value: s.clone() },
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "any", default_currency))
                    .collect(),
            },
            Value::Object(_) => {
                if val.get("amount").is_some() && val.get("currency").is_some() {
                    json_cell_to_formula_value(val, "currency", default_currency)
                } else {
                    FormulaValue::Text {
                        value: val.to_string(),
                    }
                }
            }
            Value::Null => FormulaValue::Null,
        },
    }
}

/// SQLite-backed relation provider for bounded live preview & formula evaluation.
/// Strictly enforces sensitive-column redaction via `ViewerFieldContext`.
pub(crate) struct SqliteRelationEvalProvider<'a> {
    conn: &'a Connection,
    project_uid: &'a str,
    source_record_uid: &'a str,
    viewer: &'a ViewerFieldContext,
    relation_targets: &'a HashMap<String, RelationTargetMeta>,
}

impl RelationEvalProvider for SqliteRelationEvalProvider<'_> {
    fn rel_count(&self, relation_field_uid: &str) -> FormulaValue {
        match is_field_readable_by_viewer(self.conn, relation_field_uid, self.viewer) {
            Ok(true) => {}
            Ok(false) => return FormulaValue::Redacted,
            Err(_) => {
                return FormulaValue::err(
                    "formula.relation_error",
                    "failed to verify relation permissions",
                );
            }
        }
        let Some(rel_meta) = self.relation_targets.get(relation_field_uid) else {
            return FormulaValue::Number {
                value: Decimal128::zero(),
            };
        };
        let cnt: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(1)
                 FROM tbl_relation_links l
                 JOIN tbl_records r ON r.id = l.target_record_id
                 WHERE l.relation_field_id = ?1
                   AND l.source_record_uid = ?2
                   AND l.stale_flag = 0
                   AND r.deleted_at_ms IS NULL",
                params![rel_meta.relation_field_id, self.source_record_uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        FormulaValue::Number {
            value: Decimal128::from_i64(cnt),
        }
    }

    fn rel_lookup(&self, relation_field_uid: &str, target_field_uid: &str) -> FormulaValue {
        let cfg = LookupConfig {
            relation_field_uid: relation_field_uid.to_owned(),
            target_field_uid: target_field_uid.to_owned(),
        };
        match evaluate_lookup_tx(
            self.conn,
            self.project_uid,
            self.source_record_uid,
            &cfg,
            self.viewer,
        ) {
            Ok(DerivedFieldResult::Redacted { .. }) => FormulaValue::Redacted,
            Ok(DerivedFieldResult::Error { code, detail }) => FormulaValue::Error { code, detail },
            Ok(DerivedFieldResult::LookupValues { values, .. }) => {
                let target_meta = self
                    .relation_targets
                    .get(relation_field_uid)
                    .and_then(|rel_meta| rel_meta.target_fields.get(target_field_uid));
                let (ft, ccy) = target_meta
                    .map(|m| (m.field_type.as_str(), m.currency_code.as_deref()))
                    .unwrap_or(("any", None));
                let items = values
                    .iter()
                    .map(|v| json_cell_to_formula_value(v, ft, ccy))
                    .collect();
                FormulaValue::List { items }
            }
            Ok(_) => FormulaValue::List { items: Vec::new() },
            Err(e) => FormulaValue::err("formula.relation_error", e.to_string()),
        }
    }
}

fn collect_direct_field_refs(expr: &Expr, out: &mut HashSet<String>) {
    match expr {
        Expr::FieldRef { field_uid, .. } => {
            out.insert(field_uid.clone());
        }
        Expr::Unary { expr, .. } => collect_direct_field_refs(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_direct_field_refs(left, out);
            collect_direct_field_refs(right, out);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                collect_direct_field_refs(arg, out);
            }
        }
        Expr::Null { .. } | Expr::Bool { .. } | Expr::Number { .. } | Expr::Text { .. } => {}
    }
}

/// Load active formula definitions for `table_id` and return `(field_uid, Result<Expr, FormulaValue>)`
/// sorted in topological dependency order so chained same-table formulas (`F1 -> F2`) always
/// evaluate `F1` before `F2`.
fn load_active_formula_asts_topo(
    conn: &Connection,
    table_id: i64,
    ctx: &LoadedTableFormulaContext,
) -> Result<Vec<(String, Result<Expr, FormulaValue>)>, rusqlite::Error> {
    let raw_rows: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT d.formula_field_uid, d.ast_json, d.expression_canonical
             FROM tbl_formula_defs d
             JOIN tbl_fields f ON f.id = d.formula_field_id AND f.deleted_at_ms IS NULL
             WHERE d.table_id = ?1
             ORDER BY f.position ASC, f.id ASC",
        )?;
        let rows = stmt
            .query_map([table_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut order_uids: Vec<String> = Vec::with_capacity(raw_rows.len());
    let mut asts: HashMap<String, Result<Expr, FormulaValue>> =
        HashMap::with_capacity(raw_rows.len());
    let mut direct_refs: HashMap<String, HashSet<String>> = HashMap::with_capacity(raw_rows.len());

    for (fuid, ast_json, canonical) in raw_rows {
        order_uids.push(fuid.clone());
        let parsed = if let Ok(ast) = serde_json::from_str::<Expr>(&ast_json) {
            Ok(ast)
        } else {
            match compile_formula(&canonical, &ctx.schema) {
                Ok(c) => Ok(c.ast),
                Err(diag) => Err(FormulaValue::err(&diag.code, diag.message_en)),
            }
        };
        let mut refs = HashSet::new();
        if let Ok(ref ast) = parsed {
            collect_direct_field_refs(ast, &mut refs);
        }
        direct_refs.insert(fuid.clone(), refs);
        asts.insert(fuid, parsed);
    }

    let formula_set: HashSet<&str> = order_uids.iter().map(String::as_str).collect();
    let mut in_degree: HashMap<String, usize> = HashMap::with_capacity(order_uids.len());
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();

    for fuid in &order_uids {
        let mut deg = 0usize;
        if let Some(refs) = direct_refs.get(fuid) {
            for dep in refs {
                if dep != fuid && formula_set.contains(dep.as_str()) {
                    deg += 1;
                    dependents
                        .entry(dep.clone())
                        .or_default()
                        .push(fuid.clone());
                }
            }
        }
        in_degree.insert(fuid.clone(), deg);
    }

    let mut ready: VecDeque<String> = VecDeque::new();
    for fuid in &order_uids {
        if in_degree.get(fuid).copied().unwrap_or(0) == 0 {
            ready.push_back(fuid.clone());
        }
    }

    let mut sorted_uids: Vec<String> = Vec::with_capacity(order_uids.len());
    let mut emitted: HashSet<String> = HashSet::with_capacity(order_uids.len());
    while let Some(uid) = ready.pop_front() {
        emitted.insert(uid.clone());
        sorted_uids.push(uid.clone());
        if let Some(children) = dependents.get(&uid) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.push_back(child.clone());
                    }
                }
            }
        }
    }

    // Defensive fallback if any corrupted cyclic definition exists in DB
    for fuid in &order_uids {
        if !emitted.contains(fuid) {
            sorted_uids.push(fuid.clone());
            asts.insert(
                fuid.clone(),
                Err(FormulaValue::err(
                    "formula.cycle_detected",
                    "circular formula dependency",
                )),
            );
        }
    }

    let mut out = Vec::with_capacity(sorted_uids.len());
    for uid in sorted_uids {
        if let Some(ast_res) = asts.remove(&uid) {
            out.push((uid, ast_res));
        }
    }
    Ok(out)
}

/// Convert a runtime `FormulaValue` into the live record JSON payload shape (T076/T078).
/// Returns `None` when `val` is `Redacted` (or contains a `Redacted` list element) and
/// `omit_redacted == true` so the key is completely omitted on export/agent/model channels.
fn formula_value_to_record_json(val: &FormulaValue, omit_redacted: bool) -> Option<Value> {
    match val {
        FormulaValue::Null => Some(Value::Null),
        FormulaValue::Bool { value } => Some(Value::Bool(*value)),
        FormulaValue::Number { value } => Some(Value::String(value.format_canonical())),
        FormulaValue::Currency { amount, currency } => Some(json!({
            "amount": amount.format_fixed(2),
            "currency": currency,
        })),
        FormulaValue::Text { value } => Some(Value::String(value.clone())),
        FormulaValue::Date { epoch_days } => {
            Some(Value::String(format_epoch_days(*epoch_days, "YYYY-MM-DD")))
        }
        FormulaValue::DateTime { epoch_ms } => {
            Some(Value::String(format_epoch_ms_rfc3339(*epoch_ms)))
        }
        FormulaValue::List { items } => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if item.is_redacted() {
                    return if omit_redacted {
                        None
                    } else {
                        Some(json!({
                            "__redacted": true,
                            "reason": "sensitive_source",
                        }))
                    };
                }
                if let Some(v) = formula_value_to_record_json(item, omit_redacted) {
                    out.push(v);
                }
            }
            Some(Value::Array(out))
        }
        FormulaValue::Error { code, detail } => Some(json!({
            "__error": true,
            "code": code,
            "message": detail,
        })),
        FormulaValue::Redacted => {
            if omit_redacted {
                None
            } else {
                Some(json!({
                    "__redacted": true,
                    "reason": "sensitive_source",
                }))
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CachedCellRow {
    recalc_seq: i64,
    status: String,
    value: Value,
    last_valid_value: Option<Value>,
    last_valid_at_ms: Option<i64>,
    error_code: String,
    error_detail: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RecalcPassResult {
    pub recalc_seq: i64,
    pub affected_field_uids: Vec<String>,
    pub updated_cells: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct MarkStalePassResult {
    pub recalc_seq: i64,
    pub affected_field_uids: Vec<String>,
    pub marked_cells: usize,
}

fn load_project_dep_edges(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT d.consumer_field_uid, d.dependency_field_uid
         FROM tbl_formula_deps d
         JOIN tbl_fields cf ON cf.id = d.consumer_field_id AND cf.deleted_at_ms IS NULL
         JOIN tbl_fields df ON df.id = d.dependency_field_id AND df.deleted_at_ms IS NULL
         JOIN tbl_tables ct ON ct.id = d.consumer_table_id AND ct.deleted_at_ms IS NULL
         JOIN tbl_tables dt ON dt.id = d.dependency_table_id AND dt.deleted_at_ms IS NULL
         WHERE d.project_id = ?1
         ORDER BY d.id ASC",
    )?;
    let rows = stmt
        .query_map([project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn collect_transitive_dep_uids(
    root_uid: &str,
    edges: &[(String, String)],
    extra_direct_refs: Option<&HashSet<String>>,
) -> HashSet<String> {
    let mut fwd: HashMap<&str, Vec<&str>> = HashMap::new();
    for (consumer, dep) in edges {
        fwd.entry(consumer.as_str()).or_default().push(dep.as_str());
    }
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    visited.insert(root_uid.to_owned());
    queue.push_back(root_uid.to_owned());
    if let Some(extra) = extra_direct_refs {
        for dep in extra {
            if visited.insert(dep.clone()) {
                queue.push_back(dep.clone());
            }
        }
    }
    while let Some(curr) = queue.pop_front() {
        if let Some(deps) = fwd.get(curr.as_str()) {
            for dep in deps {
                if visited.insert((*dep).to_owned()) {
                    queue.push_back((*dep).to_owned());
                }
            }
        }
    }
    visited
}

pub(crate) fn formula_depends_on_sensitive_in_conn(
    conn: &Connection,
    project_id: i64,
    formula_field_uid: &str,
    edges: &[(String, String)],
    extra_direct_refs: Option<&HashSet<String>>,
) -> Result<bool, rusqlite::Error> {
    let all_deps = collect_transitive_dep_uids(formula_field_uid, edges, extra_direct_refs);
    for dep_uid in &all_deps {
        let cfg_opt: Option<String> = conn
            .query_row(
                "SELECT f.config_json
                 FROM tbl_fields f
                 JOIN tbl_tables t ON t.id = f.table_id
                 WHERE t.project_id = ?1 AND f.field_uid = ?2 AND f.deleted_at_ms IS NULL",
                params![project_id, dep_uid],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cfg_json) = cfg_opt {
            let cfg: Value =
                serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
            if is_field_config_sensitive(&cfg) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn viewer_can_read_formula_deps_in_conn(
    conn: &Connection,
    formula_field_uid: &str,
    edges: &[(String, String)],
    extra_direct_refs: Option<&HashSet<String>>,
    viewer: &ViewerFieldContext,
    readability_cache: &mut HashMap<String, bool>,
) -> bool {
    let all_deps = collect_transitive_dep_uids(formula_field_uid, edges, extra_direct_refs);
    for dep_uid in all_deps {
        let permitted = if let Some(&cached) = readability_cache.get(&dep_uid) {
            cached
        } else {
            let ok = is_field_readable_by_viewer(conn, &dep_uid, viewer).unwrap_or(false);
            readability_cache.insert(dep_uid.clone(), ok);
            ok
        };
        if !permitted {
            return false;
        }
    }
    true
}

/// Check whether `viewer` is permitted to read `field_uid` AND every transitive upstream
/// dependency recorded in `tbl_formula_deps` within `project_id`.
pub(crate) fn viewer_can_read_transitive_deps_in_conn(
    conn: &Connection,
    project_id: i64,
    field_uid: &str,
    viewer: &ViewerFieldContext,
) -> Result<bool, rusqlite::Error> {
    let edges = load_project_dep_edges(conn, project_id)?;
    let mut readability_cache = HashMap::new();
    Ok(viewer_can_read_formula_deps_in_conn(
        conn,
        field_uid,
        &edges,
        None,
        viewer,
        &mut readability_cache,
    ))
}

fn collect_all_ast_field_refs(expr: &Expr, out: &mut HashSet<String>) {
    match expr {
        Expr::FieldRef { field_uid, .. } => {
            out.insert(field_uid.clone());
        }
        Expr::Unary { expr, .. } => collect_all_ast_field_refs(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_all_ast_field_refs(left, out);
            collect_all_ast_field_refs(right, out);
        }
        Expr::Call { name, args, .. } => {
            if matches!(
                name.as_str(),
                "REL_SUM" | "REL_AVG" | "REL_MIN" | "REL_MAX" | "LOOKUP"
            ) && args.len() >= 2
                && let Expr::Text { value, .. } = &args[1]
                && value.trim().starts_with("fld_")
            {
                out.insert(value.trim().to_owned());
            }
            for arg in args {
                collect_all_ast_field_refs(arg, out);
            }
        }
        Expr::Null { .. } | Expr::Bool { .. } | Expr::Number { .. } | Expr::Text { .. } => {}
    }
}

fn topo_sort_subset(
    subset: &HashSet<String>,
    preferred_order: &[String],
    edges: &[(String, String)],
) -> Vec<String> {
    let mut rev: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut in_degree: HashMap<String, usize> = subset.iter().map(|u| (u.clone(), 0)).collect();
    for (consumer, dep) in edges {
        if subset.contains(consumer) && subset.contains(dep) && consumer != dep {
            rev.entry(dep.as_str()).or_default().push(consumer.as_str());
            *in_degree.entry(consumer.clone()).or_insert(0) += 1;
        }
    }
    let mut ready: VecDeque<String> = VecDeque::new();
    let mut queued: HashSet<String> = HashSet::new();
    for uid in preferred_order {
        if subset.contains(uid)
            && in_degree.get(uid).copied().unwrap_or(0) == 0
            && queued.insert(uid.clone())
        {
            ready.push_back(uid.clone());
        }
    }
    for uid in subset {
        if in_degree.get(uid).copied().unwrap_or(0) == 0 && queued.insert(uid.clone()) {
            ready.push_back(uid.clone());
        }
    }
    let mut ordered = Vec::with_capacity(subset.len());
    let mut emitted: HashSet<String> = HashSet::with_capacity(subset.len());
    while let Some(node) = ready.pop_front() {
        emitted.insert(node.clone());
        ordered.push(node.clone());
        if let Some(children) = rev.get(node.as_str()) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(*child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 && queued.insert((*child).to_owned()) {
                        ready.push_back((*child).to_owned());
                    }
                }
            }
        }
    }
    for uid in preferred_order {
        if subset.contains(uid) && emitted.insert(uid.clone()) {
            ordered.push(uid.clone());
        }
    }
    for uid in subset {
        if emitted.insert(uid.clone()) {
            ordered.push(uid.clone());
        }
    }
    ordered
}

fn load_cached_cells_for_table(
    conn: &Connection,
    table_id: i64,
    record_uids: &[String],
) -> Result<HashMap<(String, String), CachedCellRow>, rusqlite::Error> {
    if record_uids.is_empty() {
        return Ok(HashMap::new());
    }
    let rec_set: HashSet<&str> = record_uids.iter().map(String::as_str).collect();
    let mut stmt = conn.prepare(
        "SELECT field_uid, record_uid, recalc_seq, status, value_json,
                last_valid_value_json, last_valid_at_ms, error_code, error_detail
         FROM tbl_computed_cache
         WHERE table_id = ?1",
    )?;
    let mut map = HashMap::new();
    let rows = stmt.query_map([table_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<i64>>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
        ))
    })?;
    for row in rows {
        let (
            field_uid,
            record_uid,
            recalc_seq,
            status,
            value_json,
            last_valid_json,
            last_valid_at_ms,
            error_code,
            error_detail,
        ) = row?;
        if !rec_set.contains(record_uid.as_str()) {
            continue;
        }
        map.insert(
            (field_uid, record_uid),
            CachedCellRow {
                recalc_seq,
                status,
                value: serde_json::from_str(&value_json).unwrap_or(Value::Null),
                last_valid_value: last_valid_json.and_then(|s| serde_json::from_str(&s).ok()),
                last_valid_at_ms,
                error_code,
                error_detail,
            },
        );
    }
    Ok(map)
}

fn load_active_records_for_recalc(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
    filter_record_ids: Option<&[i64]>,
) -> Result<Vec<(i64, RecordItem)>, TableError> {
    let mut out = Vec::new();
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, RecordItem)> {
        let raw_json: String = r.get(4)?;
        let values = match serde_json::from_str::<Value>(&raw_json) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        Ok((
            r.get::<_, i64>(0)?,
            RecordItem {
                record_uid: r.get(1)?,
                table_uid: table_uid.to_owned(),
                version: r.get(2)?,
                position: r.get(3)?,
                values,
                computed_meta: HashMap::new(),
                created_by_uid: r.get(5)?,
                updated_by_uid: r.get(6)?,
                created_at_ms: r.get(7)?,
                updated_at_ms: r.get(8)?,
            },
        ))
    };

    if let Some(ids) = filter_record_ids {
        let mut seen = HashSet::new();
        for &rec_id in ids {
            if !seen.insert(rec_id) {
                continue;
            }
            if let Some(pair) = conn
                .query_row(
                    "SELECT id, record_uid, version, position, values_json,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     FROM tbl_records
                     WHERE table_id = ?1 AND id = ?2 AND deleted_at_ms IS NULL",
                    params![table_id, rec_id],
                    map_row,
                )
                .optional()?
            {
                out.push(pair);
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, record_uid, version, position, values_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
             FROM tbl_records
             WHERE table_id = ?1 AND deleted_at_ms IS NULL
             ORDER BY position ASC, id ASC",
        )?;
        out = stmt
            .query_map([table_id], map_row)?
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(out)
}

fn resolve_affected_formula_fields(
    conn: &Connection,
    project_id: i64,
    source_table_id: i64,
    changed_field_uids: &[String],
    include_seed_formulas: bool,
) -> Result<
    (
        Vec<String>,
        HashMap<String, (i64, i64, String)>,
        Vec<(String, String)>,
    ),
    rusqlite::Error,
> {
    let formula_rows: Vec<(i64, String, i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT d.formula_field_id, d.formula_field_uid, d.table_id, t.table_uid
             FROM tbl_formula_defs d
             JOIN tbl_fields f ON f.id = d.formula_field_id AND f.deleted_at_ms IS NULL
             JOIN tbl_tables t ON t.id = d.table_id AND t.deleted_at_ms IS NULL
             WHERE d.project_id = ?1
             ORDER BY t.id ASC, f.position ASC, f.id ASC",
        )?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    if formula_rows.is_empty() {
        return Ok((Vec::new(), HashMap::new(), Vec::new()));
    }

    let mut formula_meta: HashMap<String, (i64, i64, String)> =
        HashMap::with_capacity(formula_rows.len());
    let mut preferred_order: Vec<String> = Vec::with_capacity(formula_rows.len());
    let mut source_table_formulas: Vec<String> = Vec::new();
    for (fid, fuid, tid, tuid) in formula_rows {
        preferred_order.push(fuid.clone());
        if tid == source_table_id {
            source_table_formulas.push(fuid.clone());
        }
        formula_meta.insert(fuid, (fid, tid, tuid));
    }

    let edges = load_project_dep_edges(conn, project_id)?;
    let mut target_set: HashSet<String> = HashSet::new();

    if changed_field_uids.is_empty() {
        for fuid in &source_table_formulas {
            target_set.insert(fuid.clone());
        }
        let source_fields: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT field_uid FROM tbl_fields
                 WHERE table_id = ?1 AND deleted_at_ms IS NULL",
            )?;
            let rows = stmt
                .query_map([source_table_id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            rows
        };
        for uid in topological_downstream_fields(&source_fields, &edges) {
            if formula_meta.contains_key(&uid) {
                target_set.insert(uid);
            }
        }
    } else {
        if include_seed_formulas {
            for uid in changed_field_uids {
                if formula_meta.contains_key(uid) {
                    target_set.insert(uid.clone());
                }
            }
        }
        for uid in topological_downstream_fields(changed_field_uids, &edges) {
            if formula_meta.contains_key(&uid) {
                target_set.insert(uid);
            }
        }
    }

    let ordered = topo_sort_subset(&target_set, &preferred_order, &edges);
    Ok((ordered, formula_meta, edges))
}

/// T079 + T064: Rewrite a formula consumer's AST, canonical/display expression, field config,
/// and `tbl_formula_deps` when a referenced field is replaced prior to deletion.
pub(crate) fn rewrite_formula_field_reference_in_tx(
    conn: &Connection,
    project_id: i64,
    formula_field_uid: &str,
    old_field_id: i64,
    old_field_uid: &str,
    new_field_id: i64,
    new_field_uid: &str,
    actor_uid: &str,
    now_ms: i64,
) -> Result<Option<(i64, String)>, TableError> {
    let row: Option<(i64, i64, String, String, String, String)> = conn
        .query_row(
            "SELECT d.formula_field_id, d.table_id, t.table_uid, d.ast_json,
                    d.expression_canonical, f.config_json
             FROM tbl_formula_defs d
             JOIN tbl_fields f ON f.id = d.formula_field_id AND f.deleted_at_ms IS NULL
             JOIN tbl_tables t ON t.id = d.table_id AND t.deleted_at_ms IS NULL
             WHERE d.formula_field_uid = ?1 AND d.project_id = ?2",
            params![formula_field_uid, project_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((
        formula_field_id,
        formula_table_id,
        formula_table_uid,
        ast_json,
        canonical,
        cfg_json,
    )) = row
    else {
        return Ok(None);
    };

    let ctx = load_table_formula_context(conn, project_id, formula_table_id, &formula_table_uid)
        .map_err(|e| match e {
            FormulaError::Sql(sq) => TableError::Sql(sq),
            FormulaError::Db(db) => TableError::Db(db),
            other => TableError::Validation(other.to_string()),
        })?;

    let ast = if let Ok(parsed) = serde_json::from_str::<Expr>(&ast_json) {
        parsed
    } else if let Ok(compiled) = compile_formula(&canonical, &ctx.schema) {
        compiled.ast
    } else {
        return Ok(None);
    };

    let new_ast = replace_field_in_ast(&ast, old_field_uid, new_field_uid);
    let mut direct_refs = HashSet::new();
    collect_all_ast_field_refs(&new_ast, &mut direct_refs);
    let proposed_deps: Vec<String> = direct_refs.iter().cloned().collect();
    let existing_edges = load_project_dep_edges(conn, project_id)?;
    let mut existing_graph: HashMap<String, Vec<String>> = HashMap::new();
    for (consumer, dep) in &existing_edges {
        existing_graph
            .entry(consumer.clone())
            .or_default()
            .push(dep.clone());
    }
    if detect_dependency_cycle(
        formula_field_uid,
        &proposed_deps,
        &existing_graph,
        &ctx.current_field_names,
    )
    .is_some()
    {
        return Err(TableError::Conflict(
            "table.formula.cycle_detected".to_owned(),
        ));
    }

    let new_canonical = render_canonical_expression(&new_ast);
    let new_display = render_display_expression(&new_ast, &ctx.current_field_names);
    let new_ast_json = serde_json::to_string(&new_ast)
        .map_err(|e| TableError::Validation(format!("formula.ast_serialize_failed: {e}")))?;

    // Update `tbl_formula_deps` first so transitive sensitivity reflects the replacement.
    let already_exists: i64 = conn.query_row(
        "SELECT COUNT(1) FROM tbl_formula_deps
         WHERE consumer_field_id = ?1 AND dependency_field_id = ?2 AND dep_kind = 'formula'",
        params![formula_field_id, new_field_id],
        |r| r.get(0),
    )?;
    if already_exists > 0 {
        conn.execute(
            "DELETE FROM tbl_formula_deps
             WHERE consumer_field_id = ?1 AND dependency_field_id = ?2 AND dep_kind = 'formula'",
            params![formula_field_id, old_field_id],
        )?;
    } else {
        conn.execute(
            "UPDATE tbl_formula_deps
             SET dependency_field_id = ?1, dependency_field_uid = ?2
             WHERE consumer_field_id = ?3 AND dependency_field_id = ?4 AND dep_kind = 'formula'",
            params![new_field_id, new_field_uid, formula_field_id, old_field_id],
        )?;
    }

    let edges = load_project_dep_edges(conn, project_id)?;
    let has_sens = formula_depends_on_sensitive_in_conn(
        conn,
        project_id,
        formula_field_uid,
        &edges,
        Some(&direct_refs),
    )?;

    conn.execute(
        "UPDATE tbl_formula_defs
         SET expression_canonical = ?1,
             expression_display = ?2,
             ast_json = ?3,
             depends_on_sensitive = ?4,
             updated_by_uid = ?5,
             updated_at_ms = ?6
         WHERE formula_field_id = ?7",
        params![
            new_canonical,
            new_display,
            new_ast_json,
            i64::from(has_sens),
            actor_uid,
            now_ms,
            formula_field_id,
        ],
    )?;

    let mut cfg_val: Value =
        serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
    if let Some(obj) = cfg_val.as_object_mut() {
        obj.insert("expression".to_owned(), Value::String(new_canonical));
    }
    let next_cfg_json = serde_json::to_string(&cfg_val).unwrap_or(cfg_json);
    conn.execute(
        "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![next_cfg_json, now_ms, formula_field_id],
    )?;

    Ok(Some((formula_table_id, formula_field_uid.to_owned())))
}

/// T079: Incremental topological recalculation inside an active write transaction.
/// Allocates a monotonic `recalc_seq`, marks affected cells stale, evaluates downstream formulas
/// in topological order (using full unredacted write-side values while recording `depends_on_sensitive`),
/// and commits results to `tbl_computed_cache` via `commit_computed_result`.
pub(crate) fn recalc_downstream_formulas_in_tx(
    conn: &Connection,
    project_id: i64,
    source_table_id: i64,
    changed_field_uids: &[String],
    source_record_ids: Option<&[i64]>,
    include_seed_formulas: bool,
    now_ms: i64,
) -> Result<RecalcPassResult, TableError> {
    let (affected_formula_uids, formula_meta, edges) = resolve_affected_formula_fields(
        conn,
        project_id,
        source_table_id,
        changed_field_uids,
        include_seed_formulas,
    )?;

    if affected_formula_uids.is_empty() {
        return Ok(RecalcPassResult {
            recalc_seq: 0,
            affected_field_uids: Vec::new(),
            updated_cells: 0,
        });
    }

    let recalc_seq = allocate_recalc_seq(conn, project_id)?;
    let project_uid: String = conn.query_row(
        "SELECT project_uid FROM projects WHERE id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    let admin_viewer = ViewerFieldContext::admin_web_read();

    let now_dt = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
        .unwrap_or_else(|_| OffsetDateTime::now_utc());
    let today_days = date_to_epoch_days(now_dt.date());

    // Group formulas into contiguous table runs while strictly preserving topological order.
    let mut table_runs: Vec<(i64, String, Vec<String>)> = Vec::new();
    for fuid in &affected_formula_uids {
        let Some(&(_, tid, ref tuid)) = formula_meta.get(fuid) else {
            continue;
        };
        if let Some(last) = table_runs.last_mut()
            && last.0 == tid
        {
            last.2.push(fuid.clone());
        } else {
            table_runs.push((tid, tuid.clone(), vec![fuid.clone()]));
        }
    }

    let mut updated_cells = 0usize;

    for (target_table_id, target_table_uid, batch_formula_uids) in table_runs {
        let rec_filter = if target_table_id == source_table_id {
            source_record_ids
        } else {
            None
        };
        let rec_pairs =
            load_active_records_for_recalc(conn, target_table_id, &target_table_uid, rec_filter)?;
        if rec_pairs.is_empty() {
            continue;
        }
        let rec_ids: Vec<i64> = rec_pairs.iter().map(|(id, _)| *id).collect();
        let mut recs: Vec<RecordItem> = rec_pairs.into_iter().map(|(_, r)| r).collect();

        let fields = load_fields_for_table(conn, target_table_id)?;
        for rec in &mut recs {
            hydrate_record_values_for_read(
                conn,
                project_id,
                &fields,
                &mut rec.values,
                &rec.created_by_uid,
                &rec.updated_by_uid,
                rec.created_at_ms,
                rec.updated_at_ms,
            )?;
        }
        populate_derived_relation_fields_in_tx(
            conn,
            target_table_id,
            &fields,
            &mut recs,
            &admin_viewer,
            false,
        )?;

        let ctx = load_table_formula_context(conn, project_id, target_table_id, &target_table_uid)
            .map_err(|e| match e {
                FormulaError::Sql(sq) => TableError::Sql(sq),
                FormulaError::Db(db) => TableError::Db(db),
                other => TableError::Validation(other.to_string()),
            })?;
        let topo_formulas = load_active_formula_asts_topo(conn, target_table_id, &ctx)?;
        let batch_set: HashSet<&str> = batch_formula_uids.iter().map(String::as_str).collect();

        let mut sens_by_uid: HashMap<String, bool> =
            HashMap::with_capacity(batch_formula_uids.len());
        for (fuid, ast_res) in &topo_formulas {
            if !batch_set.contains(fuid.as_str()) {
                continue;
            }
            if let Some(&(field_id, _, _)) = formula_meta.get(fuid) {
                mark_computed_cells_stale(conn, field_id, &rec_ids)?;
                let mut direct_refs = HashSet::new();
                if let Ok(ast) = ast_res {
                    collect_all_ast_field_refs(ast, &mut direct_refs);
                }
                let has_sens = formula_depends_on_sensitive_in_conn(
                    conn,
                    project_id,
                    fuid,
                    &edges,
                    Some(&direct_refs),
                )?;
                sens_by_uid.insert(fuid.clone(), has_sens);
                conn.execute(
                    "UPDATE tbl_formula_defs SET depends_on_sensitive = ?1 WHERE formula_field_id = ?2",
                    params![i64::from(has_sens), field_id],
                )?;
            }
        }

        for (rec_id, rec) in rec_ids.into_iter().zip(recs) {
            let mut env: HashMap<String, FormulaValue> =
                HashMap::with_capacity(ctx.local_fields_by_uid.len());
            for (fuid, meta) in &ctx.local_fields_by_uid {
                if meta.field_type == "formula" {
                    continue;
                }
                let val = rec.values.get(fuid).unwrap_or(&Value::Null);
                env.insert(
                    fuid.clone(),
                    json_cell_to_formula_value(
                        val,
                        &meta.field_type,
                        meta.currency_code.as_deref(),
                    ),
                );
            }

            let rel_provider = SqliteRelationEvalProvider {
                conn,
                project_uid: &project_uid,
                source_record_uid: &rec.record_uid,
                viewer: &admin_viewer,
                relation_targets: &ctx.relation_targets_by_rel_uid,
            };

            for (formula_uid, ast_res) in &topo_formulas {
                let result = match ast_res {
                    Ok(ast) => {
                        let mut eval_ctx =
                            EvalContext::new(&env, today_days, now_ms, &rel_provider);
                        eval_ast(ast, &mut eval_ctx)
                    }
                    Err(err_val) => err_val.clone(),
                };
                env.insert(formula_uid.clone(), result.clone());
                if batch_set.contains(formula_uid.as_str())
                    && let Some(&(field_id, _, _)) = formula_meta.get(formula_uid)
                {
                    let has_sens = sens_by_uid.get(formula_uid).copied().unwrap_or(false);
                    let outcome = commit_computed_result(
                        conn,
                        project_id,
                        target_table_id,
                        field_id,
                        formula_uid,
                        rec_id,
                        &rec.record_uid,
                        recalc_seq,
                        &result,
                        has_sens,
                        now_ms,
                    )?;
                    if matches!(outcome, CommitOutcome::Committed { .. }) {
                        updated_cells += 1;
                    }
                }
            }
        }
    }

    Ok(RecalcPassResult {
        recalc_seq,
        affected_field_uids: affected_formula_uids,
        updated_cells,
    })
}

/// T079: Mark downstream formula cells stale (preserving `last_valid_value_json` & `last_valid_at_ms`).
pub(crate) fn mark_downstream_formulas_stale_in_tx(
    conn: &Connection,
    project_id: i64,
    source_table_id: i64,
    changed_field_uids: &[String],
    source_record_ids: Option<&[i64]>,
    now_ms: i64,
) -> Result<MarkStalePassResult, TableError> {
    let recalc_seq = allocate_recalc_seq(conn, project_id)?;
    let (affected_formula_uids, formula_meta, edges) = resolve_affected_formula_fields(
        conn,
        project_id,
        source_table_id,
        changed_field_uids,
        true,
    )?;

    let mut marked_cells = 0usize;
    for fuid in &affected_formula_uids {
        let Some(&(field_id, target_table_id, ref target_table_uid)) = formula_meta.get(fuid)
        else {
            continue;
        };
        let rec_filter = if target_table_id == source_table_id {
            source_record_ids
        } else {
            None
        };
        let rec_pairs =
            load_active_records_for_recalc(conn, target_table_id, target_table_uid, rec_filter)?;
        if rec_pairs.is_empty() {
            continue;
        }
        let rec_ids: Vec<i64> = rec_pairs.iter().map(|(id, _)| *id).collect();
        marked_cells += mark_computed_cells_stale(conn, field_id, &rec_ids)?;

        let has_sens = formula_depends_on_sensitive_in_conn(conn, project_id, fuid, &edges, None)?;
        for (rec_id, rec) in &rec_pairs {
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO tbl_computed_cache
                    (project_id, table_id, field_id, field_uid, record_id, record_uid,
                     recalc_seq, status, value_json, value_type, currency_code,
                     last_valid_value_json, last_valid_type, last_valid_currency_code,
                     last_valid_at_ms, last_valid_seq, error_code, error_detail,
                     depends_on_sensitive, computed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'stale', 'null', 'null', NULL,
                         NULL, NULL, NULL, NULL, NULL, '', '', ?7, ?8)",
                params![
                    project_id,
                    target_table_id,
                    field_id,
                    fuid,
                    rec_id,
                    rec.record_uid,
                    i64::from(has_sens),
                    now_ms,
                ],
            )?;
            marked_cells += inserted;
        }
    }

    Ok(MarkStalePassResult {
        recalc_seq,
        affected_field_uids: affected_formula_uids,
        marked_cells,
    })
}

/// T078 + T079: Live viewer-guarded materialization of `formula` fields and `computed_meta`
/// onto `records` inside an active read/write SQLite connection. MUST be invoked immediately AFTER
/// `populate_derived_relation_fields_in_tx` so lookup/rollup inputs are already present.
///
/// SECURITY INVARIANT (PRD §3.2, T078, T079):
/// - Any sensitive local or cross-table field (direct or transitive) not readable by `viewer`
///   produces `FormulaValue::Redacted`, tainting ALL downstream expressions (`IF`, `IFERROR`,
///   `ISBLANK`, `COALESCE`, `CONCAT`, `REL_*`, `LOOKUP`) and blocking cached `last_valid_value`.
/// - Unauthorized results emit `{ "__redacted": true, "reason": "sensitive_source" }` +
///   `computed_meta.status = "redacted"` (with zero `last_valid_value`/`last_valid_at_ms`) when
///   `omit_redacted == false`, or completely omit the key from BOTH `values` and `computed_meta`
///   when `omit_redacted == true` (export / outbound / model / agent channels).
pub(crate) fn populate_formula_fields_in_tx(
    conn: &Connection,
    table_id: i64,
    fields: &[FieldDef],
    records: &mut [RecordItem],
    viewer: &ViewerFieldContext,
    omit_redacted: bool,
) -> Result<(), TableError> {
    if records.is_empty() || !fields.iter().any(|f| f.field_type == "formula") {
        return Ok(());
    }

    let (project_id, project_uid, table_uid): (i64, String, String) = conn.query_row(
        "SELECT t.project_id, p.project_uid, t.table_uid
         FROM tbl_tables t
         JOIN projects p ON p.id = t.project_id
         WHERE t.id = ?1",
        [table_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let ctx =
        load_table_formula_context(conn, project_id, table_id, &table_uid).map_err(
            |e| match e {
                FormulaError::Sql(sq) => TableError::Sql(sq),
                FormulaError::Db(db) => TableError::Db(db),
                other => TableError::Validation(other.to_string()),
            },
        )?;

    let topo_formulas = load_active_formula_asts_topo(conn, table_id, &ctx)?;
    if topo_formulas.is_empty() {
        return Ok(());
    }

    let project_edges = load_project_dep_edges(conn, project_id)?;

    // Pre-compute viewer readability once per field across the batch.
    let mut readable_map: HashMap<String, bool> =
        HashMap::with_capacity(ctx.local_fields_by_uid.len());
    for fuid in ctx.local_fields_by_uid.keys() {
        let permitted = is_field_readable_by_viewer(conn, fuid, viewer).unwrap_or(false);
        readable_map.insert(fuid.clone(), permitted);
    }

    // Pre-compute transitive dependency readability for every formula on this table.
    let mut formula_deps_permitted: HashMap<String, bool> =
        HashMap::with_capacity(topo_formulas.len());
    for (formula_uid, ast_res) in &topo_formulas {
        let mut direct_refs = HashSet::new();
        if let Ok(ast) = ast_res {
            collect_all_ast_field_refs(ast, &mut direct_refs);
        }
        let ok = viewer_can_read_formula_deps_in_conn(
            conn,
            formula_uid,
            &project_edges,
            Some(&direct_refs),
            viewer,
            &mut readable_map,
        );
        formula_deps_permitted.insert(formula_uid.clone(), ok);
    }

    // Load cached metadata from `tbl_computed_cache` in a single query.
    let rec_uids: Vec<String> = records.iter().map(|r| r.record_uid.clone()).collect();
    let cache_map = load_cached_cells_for_table(conn, table_id, &rec_uids)?;

    let derived_populated_uids: HashSet<&str> = fields
        .iter()
        .filter(|f| matches!(f.field_type.as_str(), "lookup" | "rollup"))
        .map(|f| f.field_uid.as_str())
        .collect();

    let now_dt = OffsetDateTime::now_utc();
    let today_days = date_to_epoch_days(now_dt.date());
    let now_ms = (now_dt.unix_timestamp_nanos() / 1_000_000) as i64;

    for rec in records.iter_mut() {
        let mut env: HashMap<String, FormulaValue> =
            HashMap::with_capacity(ctx.local_fields_by_uid.len());
        for (fuid, meta) in &ctx.local_fields_by_uid {
            if !readable_map.get(fuid).copied().unwrap_or(false) {
                env.insert(fuid.clone(), FormulaValue::Redacted);
                continue;
            }
            if meta.field_type == "formula" {
                continue;
            }
            match rec.values.get(fuid) {
                Some(val) => {
                    env.insert(
                        fuid.clone(),
                        json_cell_to_formula_value(
                            val,
                            &meta.field_type,
                            meta.currency_code.as_deref(),
                        ),
                    );
                }
                None => {
                    if omit_redacted && derived_populated_uids.contains(fuid.as_str()) {
                        env.insert(fuid.clone(), FormulaValue::Redacted);
                    } else {
                        env.insert(fuid.clone(), FormulaValue::Null);
                    }
                }
            }
        }

        let rel_provider = SqliteRelationEvalProvider {
            conn,
            project_uid: &project_uid,
            source_record_uid: &rec.record_uid,
            viewer,
            relation_targets: &ctx.relation_targets_by_rel_uid,
        };

        for (formula_uid, ast_res) in &topo_formulas {
            let cached = cache_map.get(&(formula_uid.clone(), rec.record_uid.clone()));
            let deps_permitted = formula_deps_permitted
                .get(formula_uid)
                .copied()
                .unwrap_or(false);

            if !deps_permitted {
                env.insert(formula_uid.clone(), FormulaValue::Redacted);
                if omit_redacted {
                    rec.values.remove(formula_uid);
                    rec.computed_meta.remove(formula_uid);
                } else {
                    rec.values.insert(
                        formula_uid.clone(),
                        json!({
                            "__redacted": true,
                            "reason": "sensitive_source",
                        }),
                    );
                    rec.computed_meta.insert(
                        formula_uid.clone(),
                        ComputedCellMetaDto {
                            status: "redacted".to_owned(),
                            recalc_seq: 0,
                            error_code: String::new(),
                            error_message: String::new(),
                            last_valid_value: None,
                            last_valid_at_ms: None,
                        },
                    );
                }
                continue;
            }

            // Preserve `stale` marker from `tbl_computed_cache` without silently overwriting on read.
            if let Some(c) = cached
                && c.status == "stale"
            {
                let display_val = c
                    .last_valid_value
                    .clone()
                    .unwrap_or_else(|| c.value.clone());
                let meta_hint = ctx.local_fields_by_uid.get(formula_uid);
                env.insert(
                    formula_uid.clone(),
                    json_cell_to_formula_value(
                        &display_val,
                        "any",
                        meta_hint.and_then(|m| m.currency_code.as_deref()),
                    ),
                );
                rec.values.insert(formula_uid.clone(), display_val);
                rec.computed_meta.insert(
                    formula_uid.clone(),
                    ComputedCellMetaDto {
                        status: "stale".to_owned(),
                        recalc_seq: c.recalc_seq,
                        error_code: c.error_code.clone(),
                        error_message: c.error_detail.clone(),
                        last_valid_value: c.last_valid_value.clone(),
                        last_valid_at_ms: c.last_valid_at_ms,
                    },
                );
                continue;
            }

            let result = match ast_res {
                Ok(ast) => {
                    let mut eval_ctx = EvalContext::new(&env, today_days, now_ms, &rel_provider);
                    eval_ast(ast, &mut eval_ctx)
                }
                Err(err_val) => err_val.clone(),
            };
            env.insert(formula_uid.clone(), result.clone());

            match formula_value_to_record_json(&result, omit_redacted) {
                None => {
                    rec.values.remove(formula_uid);
                    rec.computed_meta.remove(formula_uid);
                }
                Some(json_val) => {
                    let is_redacted_sentinel = json_val
                        .get("__redacted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if is_redacted_sentinel {
                        rec.values.insert(formula_uid.clone(), json_val);
                        rec.computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: "redacted".to_owned(),
                                recalc_seq: 0,
                                error_code: String::new(),
                                error_message: String::new(),
                                last_valid_value: None,
                                last_valid_at_ms: None,
                            },
                        );
                    } else if let FormulaValue::Error {
                        ref code,
                        ref detail,
                    } = result
                    {
                        rec.values.insert(formula_uid.clone(), json_val);
                        rec.computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: "error".to_owned(),
                                recalc_seq: cached.map(|c| c.recalc_seq).unwrap_or(0),
                                error_code: code.clone(),
                                error_message: detail.clone(),
                                last_valid_value: cached.and_then(|c| c.last_valid_value.clone()),
                                last_valid_at_ms: cached.and_then(|c| c.last_valid_at_ms),
                            },
                        );
                    } else {
                        rec.values.insert(formula_uid.clone(), json_val.clone());
                        rec.computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: "fresh".to_owned(),
                                recalc_seq: cached.map(|c| c.recalc_seq).unwrap_or(0),
                                error_code: String::new(),
                                error_message: String::new(),
                                last_valid_value: Some(json_val),
                                last_valid_at_ms: cached
                                    .and_then(|c| c.last_valid_at_ms)
                                    .or(Some(now_ms)),
                            },
                        );
                    }
                }
            }
        }
    }

    Ok(())
}

fn evaluate_bounded_preview(
    conn: &Connection,
    project_uid: &str,
    table_id: i64,
    ctx: &LoadedTableFormulaContext,
    compiled: &CompiledFormula,
    consumer_uid: Option<&str>,
    viewer: &ViewerFieldContext,
) -> Result<Option<Value>, FormulaError> {
    let first_rec: Option<(String, String)> = conn
        .query_row(
            "SELECT record_uid, values_json
             FROM tbl_records
             WHERE table_id = ?1 AND deleted_at_ms IS NULL
             ORDER BY position ASC, id ASC
             LIMIT 1",
            [table_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((record_uid, values_json)) = first_rec else {
        return Ok(None);
    };
    let mut raw_map: Map<String, Value> = serde_json::from_str(&values_json).unwrap_or_default();
    if ctx
        .local_fields_by_uid
        .values()
        .any(|m| matches!(m.field_type.as_str(), "lookup" | "rollup"))
    {
        let fields = load_fields_for_table(conn, table_id).map_err(|e| match e {
            TableError::Sql(sq) => FormulaError::Sql(sq),
            TableError::Db(db) => FormulaError::Db(db),
            other => FormulaError::Validation(other.to_string()),
        })?;
        let mut preview_recs = vec![RecordItem {
            record_uid: record_uid.clone(),
            table_uid: String::new(),
            version: 0,
            position: 0,
            values: raw_map,
            computed_meta: HashMap::new(),
            created_by_uid: String::new(),
            updated_by_uid: String::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        }];
        populate_derived_relation_fields_in_tx(
            conn,
            table_id,
            &fields,
            &mut preview_recs,
            viewer,
            false,
        )
        .map_err(|e| match e {
            TableError::Sql(sq) => FormulaError::Sql(sq),
            TableError::Db(db) => FormulaError::Db(db),
            other => FormulaError::Validation(other.to_string()),
        })?;
        raw_map = preview_recs.pop().map(|r| r.values).unwrap_or_default();
    }

    let mut readable_map: HashMap<String, bool> =
        HashMap::with_capacity(ctx.local_fields_by_uid.len());
    let mut env: HashMap<String, FormulaValue> =
        HashMap::with_capacity(ctx.local_fields_by_uid.len());
    for (fuid, meta) in &ctx.local_fields_by_uid {
        let permitted = is_field_readable_by_viewer(conn, fuid, viewer).unwrap_or(false);
        readable_map.insert(fuid.clone(), permitted);
        if !permitted {
            env.insert(fuid.clone(), FormulaValue::Redacted);
            continue;
        }
        if meta.field_type == "formula" {
            continue;
        }
        let val = raw_map.get(fuid).unwrap_or(&Value::Null);
        env.insert(
            fuid.clone(),
            json_cell_to_formula_value(val, &meta.field_type, meta.currency_code.as_deref()),
        );
    }

    let now_dt = OffsetDateTime::now_utc();
    let today_days = date_to_epoch_days(now_dt.date());
    let now_ms = (now_dt.unix_timestamp_nanos() / 1_000_000) as i64;
    let rel_provider = SqliteRelationEvalProvider {
        conn,
        project_uid,
        source_record_uid: &record_uid,
        viewer,
        relation_targets: &ctx.relation_targets_by_rel_uid,
    };

    // Pre-evaluate active same-table formulas in topological order so chained previews work!
    let topo_formulas = load_active_formula_asts_topo(conn, table_id, ctx)?;
    for (formula_uid, ast_res) in &topo_formulas {
        if consumer_uid == Some(formula_uid.as_str()) {
            continue;
        }
        let val = if !readable_map.get(formula_uid).copied().unwrap_or(false) {
            FormulaValue::Redacted
        } else {
            match ast_res {
                Ok(ast) => {
                    let mut eval_ctx = EvalContext::new(&env, today_days, now_ms, &rel_provider);
                    eval_ast(ast, &mut eval_ctx)
                }
                Err(err_val) => err_val.clone(),
            }
        };
        env.insert(formula_uid.clone(), val);
    }

    let mut eval_ctx = EvalContext::new(&env, today_days, now_ms, &rel_provider);
    let result = eval_ast(&compiled.ast, &mut eval_ctx);
    Ok(Some(result.to_json_value()))
}

/// Prepared formula compilation + cycle-checked payload for atomic transactional writes
/// (shared by `FormulaService::save_field_formula` and `TableService::add_field`).
pub(crate) struct PreparedFormula {
    pub compiled: CompiledFormula,
    pub display_expression: String,
    pub ast_json: String,
    pub db_deps: Vec<(i64, i64, String, Option<i64>)>,
    pub dto_deps: Vec<FormulaDependencyDto>,
}

/// Compile, type-check, and project-wide cycle-check a formula expression inside a transaction
/// BEFORE performing any DB mutations. Returns `FormulaError::Unprocessable` (HTTP 422) on any
/// syntax/function/arity/type error or same-table/cross-table cycle.
pub(crate) fn validate_and_prepare_formula_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    consumer_field_uid: &str,
    expression: &str,
) -> Result<PreparedFormula, FormulaError> {
    let ctx = load_table_formula_context(conn, project_id, table_id, table_uid)?;
    let compiled = compile_formula(expression, &ctx.schema).map_err(|diag| {
        let err_detail = FormulaErrorDetail::from_diagnostic(&diag);
        FormulaError::Unprocessable(Box::new(FormulaUnprocessableError {
            code: "FORMULA_INVALID".to_owned(),
            message: diag.message_en,
            error: err_detail,
            cycle_path: None,
            cycle_path_display: None,
        }))
    })?;

    let ResolvedFormulaDeps {
        db_deps,
        dto_deps,
        dep_uids_for_cycle: proposed_dep_uids,
    } = resolve_compiled_dependencies(&compiled, &ctx);
    let (existing_graph, mut field_labels) =
        load_project_dependency_graph_and_labels(conn, project_id)?;
    if !field_labels.contains_key(consumer_field_uid) {
        let table_name: String = conn
            .query_row(
                "SELECT name FROM tbl_tables WHERE id = ?1",
                [table_id],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| table_uid.to_owned());
        field_labels.insert(
            consumer_field_uid.to_owned(),
            format!("{table_name}.{consumer_field_uid}"),
        );
    }

    if let Some(cycle) = detect_dependency_cycle(
        consumer_field_uid,
        &proposed_dep_uids,
        &existing_graph,
        &field_labels,
    ) {
        let err_detail = FormulaErrorDetail::from_cycle(&cycle);
        return Err(FormulaError::Unprocessable(Box::new(
            FormulaUnprocessableError {
                code: "FORMULA_CYCLE_DETECTED".to_owned(),
                message: err_detail.message_en.clone(),
                error: err_detail,
                cycle_path: Some(cycle.cycle_field_uids),
                cycle_path_display: Some(cycle.cycle_path_display),
            },
        )));
    }

    let display_expression = render_display_expression(&compiled.ast, &ctx.current_field_names);
    let ast_json = serde_json::to_string(&compiled.ast)
        .map_err(|e| FormulaError::Validation(format!("formula.ast_serialize_failed: {e}")))?;

    Ok(PreparedFormula {
        compiled,
        display_expression,
        ast_json,
        db_deps,
        dto_deps,
    })
}

/// Persist an already validated & cycle-checked formula definition into `tbl_formula_defs`,
/// V036 `tbl_formula_deps`, and V033 `tbl_field_dependencies` inside an active transaction.
pub(crate) fn persist_prepared_formula_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    formula_field_id: i64,
    formula_field_uid: &str,
    formula_field_name: &str,
    prepared: &PreparedFormula,
    actor_uid: &str,
    now_ms: i64,
) -> Result<FormulaDefDto, FormulaError> {
    let return_type = prepared.compiled.inferred_type.as_str().to_owned();
    let sens_int = i64::from(prepared.compiled.depends_on_sensitive);
    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;

    conn.execute(
        "INSERT INTO tbl_formula_defs
            (formula_field_id, formula_field_uid, project_id, table_id,
             expression_canonical, expression_display, ast_json,
             inferred_type, currency_code, depends_on_sensitive,
             schema_version, updated_by_uid, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9, ?10, ?11, ?12, ?12)
         ON CONFLICT(formula_field_id) DO UPDATE SET
             expression_canonical = excluded.expression_canonical,
             expression_display = excluded.expression_display,
             ast_json = excluded.ast_json,
             inferred_type = excluded.inferred_type,
             depends_on_sensitive = excluded.depends_on_sensitive,
             schema_version = excluded.schema_version,
             updated_by_uid = excluded.updated_by_uid,
             updated_at_ms = excluded.updated_at_ms",
        params![
            formula_field_id,
            formula_field_uid,
            project_id,
            table_id,
            prepared.compiled.expression_canonical,
            prepared.display_expression,
            prepared.ast_json,
            return_type,
            sens_int,
            schema_version,
            actor_uid,
            now_ms,
        ],
    )?;

    register_formula_dependencies_with_relations(
        conn,
        project_id,
        table_id,
        formula_field_id,
        formula_field_uid,
        formula_field_name,
        &prepared.db_deps,
        now_ms,
    )?;

    Ok(FormulaDefDto {
        field_uid: formula_field_uid.to_owned(),
        canonical_expression: prepared.compiled.expression_canonical.clone(),
        display_expression: prepared.display_expression.clone(),
        return_type,
        ast_json: prepared.ast_json.clone(),
        dependencies: prepared.dto_deps.clone(),
        updated_at_ms: now_ms,
    })
}

fn load_formula_def_dto_in_conn(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    field_id: i64,
    field_uid: &str,
) -> Result<Option<FormulaDefDto>, FormulaError> {
    let row: Option<(String, String, String, String, i64)> = conn
        .query_row(
            "SELECT expression_canonical, expression_display, ast_json, inferred_type, updated_at_ms
             FROM tbl_formula_defs
             WHERE formula_field_id = ?1 AND table_id = ?2 AND project_id = ?3",
            params![field_id, table_id, project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;

    let Some((canonical_expression, stored_display, ast_json, return_type, updated_at_ms)) = row
    else {
        return Ok(None);
    };

    // Dynamically render `display_expression` from AST using CURRENT active field names
    // so renaming any referenced field immediately updates the displayed expression!
    let ctx = load_table_formula_context(conn, project_id, table_id, table_uid)?;
    let display_expression = if let Ok(ast) = serde_json::from_str::<Expr>(&ast_json) {
        render_display_expression(&ast, &ctx.current_field_names)
    } else if let Ok(recompiled) = compile_formula(&canonical_expression, &ctx.schema) {
        render_display_expression(&recompiled.ast, &ctx.current_field_names)
    } else {
        stored_display
    };

    // Load current dependency metadata (current table_uid & current field_name).
    let dependencies: Vec<FormulaDependencyDto> = {
        let mut stmt = conn.prepare(
            "SELECT df.field_uid, dt.table_uid, df.name
             FROM tbl_formula_deps d
             JOIN tbl_fields df ON df.id = d.dependency_field_id AND df.deleted_at_ms IS NULL
             JOIN tbl_tables dt ON dt.id = d.dependency_table_id AND dt.deleted_at_ms IS NULL
             WHERE d.consumer_field_id = ?1 AND d.dep_kind = 'formula'
             ORDER BY df.field_uid ASC",
        )?;
        let rows = stmt
            .query_map([field_id], |r| {
                Ok(FormulaDependencyDto {
                    field_uid: r.get(0)?,
                    table_uid: r.get(1)?,
                    field_name: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    Ok(Some(FormulaDefDto {
        field_uid: field_uid.to_owned(),
        canonical_expression,
        display_expression,
        return_type,
        ast_json,
        dependencies,
        updated_at_ms,
    }))
}

#[derive(Clone)]
pub struct FormulaService {
    pool: Arc<DbPool>,
}

impl FormulaService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub fn catalog() -> Vec<FunctionCatalogEntry> {
        function_catalog()
    }

    /// T077: Validate a formula expression (syntax, function catalog, arity, static types,
    /// project-wide same-table & cross-table cycle check, and bounded sensitive-safe preview).
    pub async fn validate_formula(
        &self,
        project_uid: &str,
        table_uid: &str,
        expression: &str,
        field_uid: Option<&str>,
        viewer: &ViewerFieldContext,
    ) -> Result<FormulaValidateResponse, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let expr = expression.to_owned();
        let fuid_opt = field_uid.map(str::to_owned);
        let viewer = viewer.clone();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, table_name) = match resolve_table_id(conn, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let ctx = match load_table_formula_context(conn, project_id, table_id, &tuid) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };

                let compiled = match compile_formula(&expr, &ctx.schema) {
                    Ok(c) => c,
                    Err(diag) => {
                        return Ok(Ok(FormulaValidateResponse {
                            valid: false,
                            canonical_expression: None,
                            display_expression: None,
                            inferred_type: None,
                            dependencies: Vec::new(),
                            error: Some(FormulaErrorDetail::from_diagnostic(&diag)),
                            cycle_path: None,
                            cycle_path_display: None,
                            preview: None,
                        }));
                    }
                };

                let display_expr =
                    render_display_expression(&compiled.ast, &ctx.current_field_names);
                let ResolvedFormulaDeps {
                    db_deps: _db_deps,
                    dto_deps,
                    dep_uids_for_cycle: proposed_dep_uids,
                } = resolve_compiled_dependencies(&compiled, &ctx);

                let (existing_graph, mut field_labels) =
                    match load_project_dependency_graph_and_labels(conn, project_id) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                let consumer_uid = fuid_opt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("__formula_draft__");
                if !field_labels.contains_key(consumer_uid) {
                    field_labels.insert(
                        consumer_uid.to_owned(),
                        format!("{table_name}.{consumer_uid}"),
                    );
                }

                if let Some(cycle) = detect_dependency_cycle(
                    consumer_uid,
                    &proposed_dep_uids,
                    &existing_graph,
                    &field_labels,
                ) {
                    let err_detail = FormulaErrorDetail::from_cycle(&cycle);
                    return Ok(Ok(FormulaValidateResponse {
                        valid: false,
                        canonical_expression: Some(compiled.expression_canonical),
                        display_expression: Some(display_expr),
                        inferred_type: Some(compiled.inferred_type.as_str().to_owned()),
                        dependencies: dto_deps,
                        error: Some(err_detail),
                        cycle_path: Some(cycle.cycle_field_uids),
                        cycle_path_display: Some(cycle.cycle_path_display),
                        preview: None,
                    }));
                }

                let preview = match evaluate_bounded_preview(
                    conn,
                    &puid,
                    table_id,
                    &ctx,
                    &compiled,
                    fuid_opt.as_deref(),
                    &viewer,
                ) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };

                Ok(Ok(FormulaValidateResponse {
                    valid: true,
                    canonical_expression: Some(compiled.expression_canonical),
                    display_expression: Some(display_expr),
                    inferred_type: Some(compiled.inferred_type.as_str().to_owned()),
                    dependencies: dto_deps,
                    error: None,
                    cycle_path: None,
                    cycle_path_display: None,
                    preview,
                }))
            })
            .await?
    }

    /// T077: Fetch a formula field's saved definition with `display_expression` dynamically
    /// rendered using CURRENT field names (rename-resilient).
    pub async fn get_field_formula(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
    ) -> Result<Option<FormulaDefDto>, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(conn, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let field_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_fields
                         WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(field_id) = field_id else {
                    return Ok(Err(FormulaError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                Ok(load_formula_def_dto_in_conn(
                    conn, project_id, table_id, &tuid, field_id, &fuid,
                ))
            })
            .await?
    }

    /// T077: Compile, validate, cycle-check, and atomically persist a formula field's definition
    /// into `tbl_formula_defs`, `tbl_formula_deps`, and V033 `tbl_field_dependencies`.
    /// Any syntax/type error or same-table/cross-table cycle returns `FormulaError::Unprocessable`
    /// with ZERO DB writes.
    pub async fn save_field_formula(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        expression: &str,
        actor_uid: &str,
    ) -> Result<FormulaDefDto, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let expr = expression.to_owned();
        let actor = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(&tx, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let field_row: Option<(i64, String, String, String)> = tx
                    .query_row(
                        "SELECT id, name, field_type, config_json
                         FROM tbl_fields
                         WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((field_id, field_name, field_type, cur_cfg_json)) = field_row else {
                    return Ok(Err(FormulaError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                if field_type != "formula" {
                    return Ok(Err(FormulaError::Validation(
                        "table.field.not_formula_type".to_owned(),
                    )));
                }

                let prepared = match validate_and_prepare_formula_in_tx(
                    &tx, project_id, table_id, &tuid, &fuid, &expr,
                ) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };

                let now = now_ms_utc();
                let mut cfg_val: Value = serde_json::from_str(&cur_cfg_json)
                    .unwrap_or_else(|_| Value::Object(Map::new()));
                if !cfg_val.is_object() {
                    cfg_val = Value::Object(Map::new());
                }
                if let Some(obj) = cfg_val.as_object_mut() {
                    obj.insert(
                        "expression".to_owned(),
                        Value::String(prepared.compiled.expression_canonical.clone()),
                    );
                    obj.insert(
                        "return_type".to_owned(),
                        Value::String(prepared.compiled.inferred_type.as_str().to_owned()),
                    );
                }
                let next_cfg_json =
                    serde_json::to_string(&cfg_val).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![next_cfg_json, now, field_id],
                )?;
                tx.execute(
                    "UPDATE tbl_tables
                     SET schema_version = schema_version + 1,
                         updated_by_uid = ?1,
                         updated_at_ms = ?2
                     WHERE id = ?3",
                    params![actor, now, table_id],
                )?;

                let dto = match persist_prepared_formula_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    field_id,
                    &fuid,
                    &field_name,
                    &prepared,
                    &actor,
                    now,
                ) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };

                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    std::slice::from_ref(&fuid),
                    None,
                    true,
                    now,
                ) {
                    return Ok(Err(match e {
                        TableError::Sql(sq) => FormulaError::Sql(sq),
                        TableError::Db(db) => FormulaError::Db(db),
                        TableError::NotFound(m) => FormulaError::NotFound(m),
                        other => FormulaError::Validation(other.to_string()),
                    }));
                }

                tx.commit()?;
                Ok(Ok(dto))
            })
            .await?
    }

    /// T079: Trigger explicit incremental recalculation (`mode = "recalc"`) or mark downstream
    /// formula cells stale (`mode = "mark_stale"`).
    pub async fn recalc_formulas(
        &self,
        project_uid: &str,
        table_uid: &str,
        changed_field_uids: Vec<String>,
        record_uids: Vec<String>,
        mode: &str,
    ) -> Result<RecalcFormulasResponse, FormulaError> {
        let mode_clean = mode.trim().to_owned();
        if mode_clean != "recalc" && mode_clean != "mark_stale" {
            return Err(FormulaError::Validation(
                "formula.recalc.invalid_mode".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(&tx, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms_utc();

                let record_ids_opt: Option<Vec<i64>> = if record_uids.is_empty() {
                    None
                } else {
                    let mut ids = Vec::with_capacity(record_uids.len());
                    for ruid in &record_uids {
                        if let Some(id) = tx
                            .query_row(
                                "SELECT id FROM tbl_records
                                 WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                params![table_id, ruid],
                                |r| r.get::<_, i64>(0),
                            )
                            .optional()?
                        {
                            ids.push(id);
                        }
                    }
                    Some(ids)
                };

                if mode_clean == "mark_stale" {
                    let res = match mark_downstream_formulas_stale_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        &changed_field_uids,
                        record_ids_opt.as_deref(),
                        now,
                    ) {
                        Ok(r) => r,
                        Err(e) => {
                            return Ok(Err(match e {
                                TableError::Sql(sq) => FormulaError::Sql(sq),
                                TableError::Db(db) => FormulaError::Db(db),
                                TableError::NotFound(m) => FormulaError::NotFound(m),
                                other => FormulaError::Validation(other.to_string()),
                            }));
                        }
                    };
                    tx.commit()?;
                    return Ok(Ok(RecalcFormulasResponse {
                        mode: "mark_stale".to_owned(),
                        recalc_seq: res.recalc_seq,
                        affected_field_uids: res.affected_field_uids,
                        updated_cells: None,
                        marked_cells: Some(res.marked_cells),
                    }));
                }

                let mut res = match recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &changed_field_uids,
                    record_ids_opt.as_deref(),
                    true,
                    now,
                ) {
                    Ok(r) => r,
                    Err(e) => {
                        return Ok(Err(match e {
                            TableError::Sql(sq) => FormulaError::Sql(sq),
                            TableError::Db(db) => FormulaError::Db(db),
                            TableError::NotFound(m) => FormulaError::NotFound(m),
                            other => FormulaError::Validation(other.to_string()),
                        }));
                    }
                };
                if res.recalc_seq == 0 {
                    res.recalc_seq = allocate_recalc_seq(&tx, project_id)?;
                }
                tx.commit()?;
                Ok(Ok(RecalcFormulasResponse {
                    mode: "recalc".to_owned(),
                    recalc_seq: res.recalc_seq,
                    affected_field_uids: res.affected_field_uids,
                    updated_cells: Some(res.updated_cells),
                    marked_cells: None,
                }))
            })
            .await?
    }

    /// T079: Read live viewer-guarded `computed_meta` for all formula cells of a single record.
    pub async fn get_record_computed_state(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        viewer: &ViewerFieldContext,
    ) -> Result<RecordComputedStateResponse, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let viewer = viewer.clone();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(conn, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let rec_row: Option<(i64, i64, i64, String, String, String, i64, i64)> = conn
                    .query_row(
                        "SELECT id, version, position, values_json,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                         FROM tbl_records
                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    record_id,
                    version,
                    position,
                    values_json,
                    created_by_uid,
                    updated_by_uid,
                    created_at_ms,
                    updated_at_ms,
                )) = rec_row
                else {
                    return Ok(Err(FormulaError::NotFound(
                        "table.record.not_found".to_owned(),
                    )));
                };

                let ctx = match load_table_formula_context(conn, project_id, table_id, &tuid) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let topo_formulas = load_active_formula_asts_topo(conn, table_id, &ctx)?;
                if topo_formulas.is_empty() {
                    return Ok(Ok(RecordComputedStateResponse {
                        table_uid: tuid,
                        record_uid: ruid,
                        computed_meta: HashMap::new(),
                    }));
                }

                let project_edges = load_project_dep_edges(conn, project_id)?;
                let mut readability_cache: HashMap<String, bool> = HashMap::new();
                let omit_redacted = viewer.is_agent
                    || viewer.channel == Channel::AiModelOutbound
                    || viewer.mode != OperationMode::Read;

                let mut computed_meta: HashMap<String, ComputedCellMetaDto> =
                    HashMap::with_capacity(topo_formulas.len());
                let mut missing_from_cache = false;

                for (formula_uid, ast_res) in &topo_formulas {
                    let mut direct_refs = HashSet::new();
                    if let Ok(ast) = ast_res {
                        collect_all_ast_field_refs(ast, &mut direct_refs);
                    }
                    let deps_permitted = viewer_can_read_formula_deps_in_conn(
                        conn,
                        formula_uid,
                        &project_edges,
                        Some(&direct_refs),
                        &viewer,
                        &mut readability_cache,
                    );
                    if !deps_permitted {
                        if !omit_redacted {
                            computed_meta.insert(
                                formula_uid.clone(),
                                ComputedCellMetaDto {
                                    status: "redacted".to_owned(),
                                    recalc_seq: 0,
                                    error_code: String::new(),
                                    error_message: String::new(),
                                    last_valid_value: None,
                                    last_valid_at_ms: None,
                                },
                            );
                        }
                        continue;
                    }

                    let field_id = ctx.local_fields_by_uid.get(formula_uid).map(|m| m.field_id);
                    if let Some(fid) = field_id
                        && let Some(cell) = read_computed_cell_guarded(conn, fid, record_id, true)?
                    {
                        computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: cell.status,
                                recalc_seq: cell.recalc_seq,
                                error_code: cell.error_code,
                                error_message: cell.error_detail,
                                last_valid_value: cell.last_valid_value,
                                last_valid_at_ms: cell.last_valid_at_ms,
                            },
                        );
                    } else {
                        missing_from_cache = true;
                    }
                }

                // Fallback live computation only for any formula cells not yet cached.
                if missing_from_cache {
                    let fields = match load_fields_for_table(conn, table_id) {
                        Ok(f) => f,
                        Err(e) => {
                            return Ok(Err(FormulaError::Validation(e.to_string())));
                        }
                    };
                    let values = match serde_json::from_str::<Value>(&values_json) {
                        Ok(Value::Object(m)) => m,
                        _ => Map::new(),
                    };
                    let mut rec = RecordItem {
                        record_uid: ruid.clone(),
                        table_uid: tuid.clone(),
                        version,
                        position,
                        values,
                        computed_meta: HashMap::new(),
                        created_by_uid,
                        updated_by_uid,
                        created_at_ms,
                        updated_at_ms,
                    };
                    let _ = hydrate_record_values_for_read(
                        conn,
                        project_id,
                        &fields,
                        &mut rec.values,
                        &rec.created_by_uid,
                        &rec.updated_by_uid,
                        rec.created_at_ms,
                        rec.updated_at_ms,
                    );
                    let _ = populate_derived_relation_fields_in_tx(
                        conn,
                        table_id,
                        &fields,
                        std::slice::from_mut(&mut rec),
                        &viewer,
                        omit_redacted,
                    );
                    let _ = populate_formula_fields_in_tx(
                        conn,
                        table_id,
                        &fields,
                        std::slice::from_mut(&mut rec),
                        &viewer,
                        omit_redacted,
                    );
                    for (k, v) in rec.computed_meta {
                        computed_meta.entry(k).or_insert(v);
                    }
                }

                Ok(Ok(RecordComputedStateResponse {
                    table_uid: tuid,
                    record_uid: ruid,
                    computed_meta,
                }))
            })
            .await?
    }
}

// ============================================================================
// Unit Tests (T077, T078, T079 against Real V001..V036 Migrations)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MIGRATIONS, run_migrations};

    fn sample_schema() -> Vec<FieldSchemaRef> {
        vec![
            FieldSchemaRef {
                field_uid: "fld_price".to_owned(),
                name: "Unit Price".to_owned(),
                field_type: "currency".to_owned(),
                is_sensitive: false,
                currency_code: Some("USD".to_owned()),
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_qty".to_owned(),
                name: "Qty".to_owned(),
                field_type: "integer".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_name".to_owned(),
                name: "Name".to_owned(),
                field_type: "text".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_due".to_owned(),
                name: "Due Date".to_owned(),
                field_type: "date".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_secret".to_owned(),
                name: "Secret Margin".to_owned(),
                field_type: "currency".to_owned(),
                is_sensitive: true,
                currency_code: Some("USD".to_owned()),
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_assets".to_owned(),
                name: "Assets".to_owned(),
                field_type: "relation".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::from([(
                    "fld_ast_cost".to_owned(),
                    ("Cost".to_owned(), "currency".to_owned(), false),
                )]),
            },
        ]
    }

    #[test]
    fn t077_field_rename_never_breaks_formula_and_catalog_is_bilingual() {
        let catalog = function_catalog();
        assert!(catalog.len() >= 35);
        for entry in &catalog {
            assert!(!entry.summary_zh.is_empty());
            assert!(!entry.summary_en.is_empty());
            assert!(!entry.example.is_empty());
            assert_eq!(entry.example, entry.example_formula);
        }

        let schema = sample_schema();
        let compiled = compile_formula("{Unit Price} * {Qty}", &schema).unwrap();
        assert_eq!(compiled.expression_canonical, "({fld_price} * {fld_qty})");
        assert_eq!(compiled.inferred_type, StaticType::Currency);

        // Simulate renaming "Unit Price" -> "月单价"
        let renamed_names = HashMap::from([
            ("fld_price".to_owned(), "月单价".to_owned()),
            ("fld_qty".to_owned(), "台数".to_owned()),
        ]);
        assert_eq!(
            render_display_expression(&compiled.ast, &renamed_names),
            "({月单价} * {台数})"
        );
    }

    #[test]
    fn t077_cycle_detection_returns_full_cycle_path() {
        let existing = HashMap::from([
            ("fld_b".to_owned(), vec!["fld_c".to_owned()]),
            ("fld_c".to_owned(), vec!["fld_a".to_owned()]),
        ]);
        let labels = HashMap::from([
            ("fld_a".to_owned(), "A".to_owned()),
            ("fld_b".to_owned(), "B".to_owned()),
            ("fld_c".to_owned(), "C".to_owned()),
        ]);
        let report =
            detect_dependency_cycle("fld_a", &["fld_b".to_owned()], &existing, &labels).unwrap();
        assert_eq!(
            report.cycle_field_uids,
            vec!["fld_a", "fld_b", "fld_c", "fld_a"]
        );
        assert_eq!(report.cycle_path_display, "A -> B -> C -> A");
    }

    #[test]
    fn t078_strict_null_zero_empty_error_and_exact_currency_math() {
        let schema = sample_schema();
        let fields = HashMap::from([
            (
                "fld_price".to_owned(),
                FormulaValue::Currency {
                    amount: Decimal128::parse("0.10").unwrap(),
                    currency: "USD".to_owned(),
                },
            ),
            (
                "fld_qty".to_owned(),
                FormulaValue::Number {
                    value: Decimal128::from_i64(0),
                },
            ),
            (
                "fld_name".to_owned(),
                FormulaValue::Text {
                    value: String::new(),
                },
            ),
            (
                "fld_due".to_owned(),
                FormulaValue::Date {
                    epoch_days: date_to_epoch_days(parse_iso_date("2026-01-31").unwrap()),
                },
            ),
        ]);
        let today = date_to_epoch_days(parse_iso_date("2026-01-24").unwrap());
        let rel = EmptyRelationProvider;

        // Exact decimal: 0.1 + 0.2 == 0.3 (no IEEE-754 drift!)
        let c1 = compile_formula("0.1 + 0.2 == 0.3", &schema).unwrap();
        let mut ctx = EvalContext::new(&fields, today, 0, &rel);
        assert_eq!(
            eval_ast(&c1.ast, &mut ctx),
            FormulaValue::Bool { value: true }
        );

        // Strict Null vs 0 vs "" distinction
        let c2 = compile_formula("ISBLANK(BLANK())", &schema).unwrap();
        let c3 = compile_formula("ISBLANK({Qty})", &schema).unwrap();
        let c4 = compile_formula("ISBLANK({Name})", &schema).unwrap();
        let c5 = compile_formula("{Qty} == {Name}", &schema).unwrap();
        let c6 = compile_formula("{Qty} == BLANK()", &schema).unwrap();
        assert_eq!(
            eval_ast(&c2.ast, &mut ctx),
            FormulaValue::Bool { value: true }
        );
        assert_eq!(
            eval_ast(&c3.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );
        assert_eq!(
            eval_ast(&c4.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );
        assert_eq!(
            eval_ast(&c5.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );
        assert_eq!(
            eval_ast(&c6.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );

        // Division by zero returns Error (never 0!), caught explicitly by IFERROR
        let c_div = compile_formula("10 / {Qty}", &schema).unwrap();
        assert!(eval_ast(&c_div.ast, &mut ctx).is_error());
        let c_iferr = compile_formula("IFERROR(10 / {Qty}, 99)", &schema).unwrap();
        assert_eq!(
            eval_ast(&c_iferr.ast, &mut ctx),
            FormulaValue::Number {
                value: Decimal128::from_i64(99)
            }
        );

        // Short-circuit IF avoids division by zero
        let c_if = compile_formula("IF({Qty} == 0, 0, 10 / {Qty})", &schema).unwrap();
        assert_eq!(
            eval_ast(&c_if.ast, &mut ctx),
            FormulaValue::Number {
                value: Decimal128::from_i64(0)
            }
        );

        // Date arithmetic with month-end clamping (2026-01-31 + 1 month = 2026-02-28)
        let c_date = compile_formula(
            "FORMAT_DATE(DATE_ADD({Due Date}, 1, \"month\"), \"YYYY-MM-DD\")",
            &schema,
        )
        .unwrap();
        assert_eq!(
            eval_ast(&c_date.ast, &mut ctx),
            FormulaValue::Text {
                value: "2026-02-28".to_owned()
            }
        );
        let c_diff = compile_formula("DATE_DIFF({Due Date}, TODAY(), \"day\")", &schema).unwrap();
        assert_eq!(
            eval_ast(&c_diff.ast, &mut ctx),
            FormulaValue::Number {
                value: Decimal128::from_i64(7)
            }
        );

        // Cross-currency addition without FX rate MUST error!
        let mixed_fields = HashMap::from([
            (
                "fld_price".to_owned(),
                FormulaValue::Currency {
                    amount: Decimal128::parse("30.00").unwrap(),
                    currency: "USD".to_owned(),
                },
            ),
            (
                "fld_secret".to_owned(),
                FormulaValue::Currency {
                    amount: Decimal128::parse("100.00").unwrap(),
                    currency: "CNY".to_owned(),
                },
            ),
        ]);
        let mut mixed_ctx = EvalContext::new(&mixed_fields, today, 0, &rel);
        let c_mix = compile_formula("{Unit Price} + {Secret Margin}", &schema).unwrap();
        match eval_ast(&c_mix.ast, &mut mixed_ctx) {
            FormulaValue::Error { code, .. } => assert_eq!(code, "currency.mixed_without_fx"),
            other => panic!("expected currency mismatch error, got {other:?}"),
        }

        // Sensitive Redacted taint propagates even through IFERROR and ISBLANK!
        let redacted_fields = HashMap::from([("fld_secret".to_owned(), FormulaValue::Redacted)]);
        let mut red_ctx = EvalContext::new(&redacted_fields, today, 0, &rel);
        let c_leak = compile_formula("IFERROR({Secret Margin}, 0)", &schema).unwrap();
        assert_eq!(eval_ast(&c_leak.ast, &mut red_ctx), FormulaValue::Redacted);

        // Audit edge-case regressions: high-scale div, negative-digit rounding, negative LEFT/RIGHT/MID count, DateTime RFC3339
        let tiny = Decimal128::parse("0.0000000001").unwrap();
        let one = Decimal128::from_i64(1);
        assert_eq!(tiny.div(one, 4).unwrap().format_canonical(), "0");
        assert_eq!(
            Decimal128::parse("14.9")
                .unwrap()
                .round_half_up(-1)
                .unwrap()
                .format_canonical(),
            "10"
        );
        assert_eq!(
            Decimal128::parse("10.1")
                .unwrap()
                .round_away_from_zero(-1)
                .unwrap()
                .format_canonical(),
            "20"
        );
        assert_eq!(
            Decimal128::parse("19.9")
                .unwrap()
                .round_toward_zero(-1)
                .unwrap()
                .format_canonical(),
            "10"
        );
        let c_neg_left = compile_formula("LEFT(\"NOOKREL\", -1)", &schema).unwrap();
        let c_neg_mid = compile_formula("MID(\"NOOKREL\", 1, -1)", &schema).unwrap();
        assert!(eval_ast(&c_neg_left.ast, &mut ctx).is_error());
        assert!(eval_ast(&c_neg_mid.ast, &mut ctx).is_error());
        let dt_val = FormulaValue::DateTime { epoch_ms: 0 };
        assert_eq!(
            dt_val.to_json_value(),
            Value::String("1970-01-01T00:00:00Z".to_owned())
        );
    }

    #[test]
    fn t079_monotonic_recalc_seq_failure_recovery_and_t064_dependency_check() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        run_migrations(&mut conn, MIGRATIONS, None).unwrap();

        // Seed real user, project, table, fields, and record to exercise real V032/V033/V036 FKs.
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_1', 'alice', 'alice', 'hash', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let user_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_1', 'Demo', ?1, 1000)",
            [user_id],
        )
        .unwrap();
        let project_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_tables
                (table_uid, project_id, name, description, primary_field_uid, schema_version,
                 created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('tbl_1', ?1, 'Orders', '', 'fld_price', 1, 'usr_1', 'usr_1', 1000, 1000)",
            [project_id],
        )
        .unwrap();
        let table_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_fields
                (field_uid, table_id, name, field_type, position, is_primary, created_at_ms, updated_at_ms)
             VALUES ('fld_price', ?1, 'Price', 'decimal', 0, 1, 1000, 1000)",
            [table_id],
        )
        .unwrap();
        let price_field_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_fields
                (field_uid, table_id, name, field_type, position, is_primary, created_at_ms, updated_at_ms)
             VALUES ('fld_total', ?1, 'Total', 'formula', 1, 0, 1000, 1000)",
            [table_id],
        )
        .unwrap();
        let total_field_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_records
                (record_uid, table_id, version, position, values_json,
                 created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_1', ?1, 1, 0, '{}', 'usr_1', 'usr_1', 1000, 1000)",
            [table_id],
        )
        .unwrap();
        let record_id = conn.last_insert_rowid();

        // Allocate seq 1 and seq 2 (simulating two rapid edits returning OUT OF ORDER!)
        let seq1 = allocate_recalc_seq(&conn, project_id).unwrap();
        let seq2 = allocate_recalc_seq(&conn, project_id).unwrap();
        assert_eq!(seq1, 1);
        assert_eq!(seq2, 2);

        // seq 2 finishes FIRST and commits value 200
        let out2 = commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq2,
            &FormulaValue::Number {
                value: Decimal128::from_i64(200),
            },
            false,
            10_000,
        )
        .unwrap();
        assert_eq!(out2, CommitOutcome::Committed { recalc_seq: 2 });

        // seq 1 finishes LATE (out-of-order) with stale value 100 -> MUST BE REJECTED!
        let out1 = commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq1,
            &FormulaValue::Number {
                value: Decimal128::from_i64(100),
            },
            false,
            10_050,
        )
        .unwrap();
        assert_eq!(
            out1,
            CommitOutcome::RejectedStaleSeq {
                incoming_seq: 1,
                current_seq: 2
            }
        );

        let cell = read_computed_cell_guarded(&conn, total_field_id, record_id, true)
            .unwrap()
            .unwrap();
        assert_eq!(cell.value, Value::String("200".to_owned()));
        assert_eq!(cell.last_valid_at_ms, Some(10_000));

        // seq 3 fails (DivByZero) -> preserves last_valid_value ("200") & last_valid_at_ms (10_000)!
        let seq3 = allocate_recalc_seq(&conn, project_id).unwrap();
        commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq3,
            &FormulaValue::err("formula.div_by_zero", "division by zero"),
            true, // mark sensitive dependency to test guard below
            20_000,
        )
        .unwrap();

        let err_cell = read_computed_cell_guarded(&conn, total_field_id, record_id, true)
            .unwrap()
            .unwrap();
        assert_eq!(err_cell.status, "error");
        assert_eq!(err_cell.error_code, "formula.div_by_zero");
        assert_eq!(
            err_cell.last_valid_value,
            Some(Value::String("200".to_owned()))
        );
        assert_eq!(err_cell.last_valid_at_ms, Some(10_000));

        // Unauthorized viewer on sensitive formula gets Redacted (NOT last_valid_value!)
        let redacted_cell = read_computed_cell_guarded(&conn, total_field_id, record_id, false)
            .unwrap()
            .unwrap();
        assert_eq!(redacted_cell.status, "redacted");
        assert_eq!(redacted_cell.value, Value::Null);
        assert_eq!(redacted_cell.last_valid_value, None);

        // seq 4 fixes the error -> recovers cleanly to 'fresh'!
        let seq4 = allocate_recalc_seq(&conn, project_id).unwrap();
        commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq4,
            &FormulaValue::Number {
                value: Decimal128::from_i64(250),
            },
            false,
            30_000,
        )
        .unwrap();
        let fixed_cell = read_computed_cell_guarded(&conn, total_field_id, record_id, true)
            .unwrap()
            .unwrap();
        assert_eq!(fixed_cell.status, "fresh");
        assert_eq!(fixed_cell.error_code, "");
        assert_eq!(fixed_cell.value, Value::String("250".to_owned()));
        assert_eq!(fixed_cell.last_valid_at_ms, Some(30_000));

        // T064 V033 dependency registry check before deleting a referenced field
        register_formula_dependencies(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            "Total",
            &[(table_id, price_field_id, "fld_price".to_owned())],
            30_000,
        )
        .unwrap();
        let impact = check_field_delete_impact(&conn, price_field_id, "fld_price").unwrap();
        assert!(impact.has_dependents);
        assert_eq!(impact.dependents.len(), 1);
        assert_eq!(impact.dependents[0].consumer_kind, "formula");
        assert_eq!(impact.dependents[0].consumer_uid, "fld_total");
        assert_eq!(impact.dependents[0].consumer_label, "Total");
    }
}
