#![allow(
    clippy::too_many_arguments,
    clippy::should_implement_trait,
    clippy::type_complexity
)]

//! Pure deterministic Restricted Field Formula Compiler, AST, Decimal128 Fixed-Point Math,
//! Bilingual Function Catalog, Cycle & Topological Dependency Graph, and Taint-Preserving Evaluator.
//!
//! Boundary: zero database, network, filesystem, or OS clock dependencies (compiles identically
//! on native server targets and wasm32-unknown-unknown).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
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

    pub fn from_json_value(v: &Value) -> Option<Self> {
        match v {
            Value::Number(n) => Self::parse(&n.to_string()),
            Value::String(s) => Self::parse(s),
            Value::Object(m) => m.get("amount").and_then(Self::from_json_value),
            _ => None,
        }
    }

    pub fn to_f64_canonical(self) -> Option<f64> {
        self.format_canonical()
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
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

pub fn date_add(d: Date, amount: i64, unit: &str) -> Option<Date> {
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

pub fn format_epoch_days(epoch_days: i64, pattern: &str) -> String {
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

pub fn format_epoch_ms_rfc3339(epoch_ms: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(epoch_ms) * 1_000_000)
        .ok()
        .and_then(|dt| dt.replace_nanosecond(0).ok())
        .and_then(|dt| dt.format(&Rfc3339).ok())
        .unwrap_or_else(|| epoch_ms.to_string())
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
