//! Shared deterministic workbook calculation core compiled identically to both
//! native Rust (backend) and WebAssembly (`wasm32-unknown-unknown`, browser worker).
//!
//! Zero OS, network, database, or async dependencies.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const ENGINE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DateSystem {
    #[default]
    #[serde(rename = "1900")]
    Date1900,
    #[serde(rename = "1904")]
    Date1904,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalcError {
    #[serde(rename = "#DIV/0!")]
    Div0,
    #[serde(rename = "#VALUE!")]
    Value,
    #[serde(rename = "#NAME?")]
    Name,
    #[serde(rename = "#N/A")]
    Na,
    #[serde(rename = "#REF!")]
    Ref,
    #[serde(rename = "#NUM!")]
    Num,
    #[serde(rename = "#NULL!")]
    Null,
    #[serde(rename = "#SPILL!")]
    Spill,
    #[serde(rename = "#CALC!")]
    Calc,
}

impl CalcError {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Div0 => "#DIV/0!",
            Self::Value => "#VALUE!",
            Self::Name => "#NAME?",
            Self::Na => "#N/A",
            Self::Ref => "#REF!",
            Self::Num => "#NUM!",
            Self::Null => "#NULL!",
            Self::Spill => "#SPILL!",
            Self::Calc => "#CALC!",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "#DIV/0!" => Some(Self::Div0),
            "#VALUE!" => Some(Self::Value),
            "#NAME?" => Some(Self::Name),
            "#N/A" => Some(Self::Na),
            "#REF!" => Some(Self::Ref),
            "#NUM!" => Some(Self::Num),
            "#NULL!" => Some(Self::Null),
            "#SPILL!" => Some(Self::Spill),
            "#CALC!" => Some(Self::Calc),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum CellValue {
    #[default]
    Empty,
    Number(f64),
    Bool(bool),
    String(String),
    Error(CalcError),
}

impl CellValue {
    pub fn value_type_str(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Number(_) => "number",
            Self::Bool(_) => "bool",
            Self::String(_) => "string",
            Self::Error(_) => "error",
        }
    }

    pub fn display_string(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Number(n) => format_excel_number(*n),
            Self::Bool(b) => {
                if *b {
                    "TRUE".to_owned()
                } else {
                    "FALSE".to_owned()
                }
            }
            Self::String(s) => s.clone(),
            Self::Error(e) => e.as_str().to_owned(),
        }
    }

    pub fn to_number(&self) -> Result<f64, CalcError> {
        match self {
            Self::Empty => Ok(0.0),
            Self::Number(n) => Ok(*n),
            Self::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Self::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    Ok(0.0)
                } else {
                    t.parse::<f64>().map_err(|_| CalcError::Value)
                }
            }
            Self::Error(e) => Err(*e),
        }
    }

    pub fn to_bool(&self) -> Result<bool, CalcError> {
        match self {
            Self::Empty => Ok(false),
            Self::Bool(b) => Ok(*b),
            Self::Number(n) => Ok(*n != 0.0),
            Self::String(s) => match s.trim().to_ascii_uppercase().as_str() {
                "TRUE" => Ok(true),
                "FALSE" => Ok(false),
                _ => Err(CalcError::Value),
            },
            Self::Error(e) => Err(*e),
        }
    }

    pub fn to_text(&self) -> Result<String, CalcError> {
        match self {
            Self::Empty => Ok(String::new()),
            Self::String(s) => Ok(s.clone()),
            Self::Number(_) | Self::Bool(_) => Ok(self.display_string()),
            Self::Error(e) => Err(*e),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalcCellInput {
    pub row: u32,
    pub col: u32,
    #[serde(default)]
    pub raw: Option<String>,
    #[serde(default)]
    pub formula: Option<String>,
    #[serde(default)]
    pub value: Option<CellValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalcSheetInput {
    pub name: String,
    #[serde(default)]
    pub cells: Vec<CalcCellInput>,
    #[serde(default)]
    pub hidden_rows: Vec<u32>,
    #[serde(default)]
    pub filtered_rows: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalcNamedRange {
    pub name: String,
    #[serde(default)]
    pub scope_sheet: Option<String>,
    pub ref_expr: String,
}

fn default_true_calc() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalcTableDef {
    pub name: String,
    pub sheet: String,
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default = "default_true_calc")]
    pub has_header: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookCalcRequest {
    #[serde(default)]
    pub date_system: DateSystem,
    /// Optional fixed clock serial (for deterministic TODAY/NOW tests).
    #[serde(default)]
    pub fixed_clock_serial: Option<i64>,
    #[serde(default)]
    pub sheets: Vec<CalcSheetInput>,
    #[serde(default)]
    pub named_ranges: Vec<CalcNamedRange>,
    #[serde(default)]
    pub tables: Vec<CalcTableDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalcCellOutput {
    pub sheet: String,
    pub row: u32,
    pub col: u32,
    pub address: String,
    pub formula: Option<String>,
    pub value: CellValue,
    pub display_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spill_shape: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spilled_from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookCalcResponse {
    pub engine_version: u32,
    pub date_system: DateSystem,
    pub cells: Vec<CalcCellOutput>,
    pub cycles: Vec<String>,
}

// =========================================================================
// Coordinate & Excel Date System Helpers
// =========================================================================

pub fn col_index_to_letters(mut col: u32) -> String {
    let mut out = Vec::new();
    let mut n = col + 1;
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push((b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    out.reverse();
    col = out.len() as u32;
    let _ = col;
    out.into_iter().collect()
}

pub fn col_letters_to_index(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut acc: u32 = 0;
    for ch in letters.chars() {
        let u = ch.to_ascii_uppercase();
        if !u.is_ascii_uppercase() {
            return None;
        }
        acc = acc * 26 + (u as u32 - 'A' as u32 + 1);
    }
    Some(acc - 1)
}

pub fn format_cell_address(row: u32, col: u32) -> String {
    format!("{}{}", col_index_to_letters(col), row + 1)
}

pub fn parse_cell_address(s: &str) -> Option<(u32, u32)> {
    let (r, c, _, _) = parse_cell_address_flags(s)?;
    Some((r, c))
}

pub fn parse_cell_address_flags(s: &str) -> Option<(u32, u32, bool, bool)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let abs_col = if i < bytes.len() && bytes[i] == b'$' {
        i += 1;
        true
    } else {
        false
    };
    let col_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == col_start || i - col_start > 3 {
        return None;
    }
    let col = col_letters_to_index(&s[col_start..i])?;
    let abs_row = if i < bytes.len() && bytes[i] == b'$' {
        i += 1;
        true
    } else {
        false
    };
    let row_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == row_start || i != bytes.len() {
        return None;
    }
    let row_1based: u32 = s[row_start..i].parse().ok()?;
    if row_1based == 0 || row_1based > 1_048_576 {
        return None;
    }
    Some((row_1based - 1, col, abs_row, abs_col))
}

pub fn format_cell_address_flags(row: u32, col: u32, abs_row: bool, abs_col: bool) -> String {
    format!(
        "{}{}{}{}",
        if abs_col { "$" } else { "" },
        col_index_to_letters(col),
        if abs_row { "$" } else { "" },
        row + 1
    )
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(m);
    let d = u64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

/// Convert calendar (year, month, day) to Excel date serial for 1900 or 1904 date system.
pub fn ymd_to_serial(
    year: i32,
    month: i32,
    day: i32,
    system: DateSystem,
) -> Result<i64, CalcError> {
    let y_adj = if (0..1900).contains(&year) {
        year + 1900
    } else {
        year
    };
    if !(1900..=9999).contains(&y_adj) {
        return Err(CalcError::Num);
    }
    // Handle month/day overflow/underflow just like Excel DATE(y, m, d)
    let total_months = (y_adj - 1) * 12 + (month - 1);
    let norm_y = total_months.div_euclid(12) + 1;
    let norm_m = (total_months.rem_euclid(12) + 1) as u32;
    let epoch_days = days_from_civil(norm_y, norm_m, 1) + i64::from(day - 1);

    match system {
        DateSystem::Date1900 => {
            // 1899-12-31 is day -25568 from 1970-01-01; Excel 1900 serial 1 = 1900-01-01
            let base_1899_12_31 = days_from_civil(1899, 12, 31);
            let mut serial = epoch_days - base_1899_12_31;
            // Excel 1900 leap-year bug: dates >= 1900-03-01 (serial >= 60) are shifted +1
            if serial >= 60 {
                serial += 1;
            }
            if serial < 0 {
                return Err(CalcError::Num);
            }
            Ok(serial)
        }
        DateSystem::Date1904 => {
            let base_1904_01_01 = days_from_civil(1904, 1, 1);
            let serial = epoch_days - base_1904_01_01;
            if serial < 0 {
                return Err(CalcError::Num);
            }
            Ok(serial)
        }
    }
}

/// Convert Excel date serial back to (year, month, day).
pub fn serial_to_ymd(serial: i64, system: DateSystem) -> Result<(i32, u32, u32), CalcError> {
    if serial < 0 {
        return Err(CalcError::Num);
    }
    match system {
        DateSystem::Date1900 => {
            if serial == 0 {
                return Ok((1900, 1, 0));
            }
            if serial == 60 {
                return Ok((1900, 2, 29));
            }
            let adj = if serial > 60 { serial - 1 } else { serial };
            let base = days_from_civil(1899, 12, 31);
            Ok(civil_from_days(base + adj))
        }
        DateSystem::Date1904 => {
            let base = days_from_civil(1904, 1, 1);
            Ok(civil_from_days(base + serial))
        }
    }
}

// =========================================================================
// Tokenizer & AST Parser
// =========================================================================

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    String(String),
    Bool(bool),
    Error(CalcError),
    Ident(String),
    QuotedSheet(String),
    StructSpec(String),
    LParen,
    RParen,
    Comma,
    Colon,
    Bang,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Percent,
    Amp,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

fn tokenize(input: &str) -> Result<Vec<Token>, CalcError> {
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '[' => {
                let start = i;
                let mut depth = 0usize;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '[' {
                        depth += 1;
                    } else if chars[i] == ']' {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            i += 1;
                            closed = true;
                            break;
                        }
                    }
                    i += 1;
                }
                if !closed {
                    return Err(CalcError::Value);
                }
                let spec: String = chars[start..i].iter().collect();
                out.push(Token::StructSpec(spec));
            }
            '(' => {
                out.push(Token::LParen);
                i += 1;
            }
            ')' => {
                out.push(Token::RParen);
                i += 1;
            }
            ',' => {
                out.push(Token::Comma);
                i += 1;
            }
            ':' => {
                out.push(Token::Colon);
                i += 1;
            }
            '!' => {
                out.push(Token::Bang);
                i += 1;
            }
            '+' => {
                out.push(Token::Plus);
                i += 1;
            }
            '-' => {
                out.push(Token::Minus);
                i += 1;
            }
            '*' => {
                out.push(Token::Star);
                i += 1;
            }
            '/' => {
                out.push(Token::Slash);
                i += 1;
            }
            '^' => {
                out.push(Token::Caret);
                i += 1;
            }
            '%' => {
                out.push(Token::Percent);
                i += 1;
            }
            '&' => {
                out.push(Token::Amp);
                i += 1;
            }
            '=' => {
                out.push(Token::Eq);
                i += 1;
            }
            '<' => {
                if i + 1 < chars.len() && chars[i + 1] == '=' {
                    out.push(Token::Le);
                    i += 2;
                } else if i + 1 < chars.len() && chars[i + 1] == '>' {
                    out.push(Token::Ne);
                    i += 2;
                } else {
                    out.push(Token::Lt);
                    i += 1;
                }
            }
            '>' => {
                if i + 1 < chars.len() && chars[i + 1] == '=' {
                    out.push(Token::Ge);
                    i += 2;
                } else {
                    out.push(Token::Gt);
                    i += 1;
                }
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '"' {
                        if i + 1 < chars.len() && chars[i + 1] == '"' {
                            s.push('"');
                            i += 2;
                        } else {
                            i += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        s.push(chars[i]);
                        i += 1;
                    }
                }
                if !closed {
                    return Err(CalcError::Value);
                }
                out.push(Token::String(s));
            }
            '\'' => {
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\'' {
                        if i + 1 < chars.len() && chars[i + 1] == '\'' {
                            s.push('\'');
                            i += 2;
                        } else {
                            i += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        s.push(chars[i]);
                        i += 1;
                    }
                }
                if !closed {
                    return Err(CalcError::Value);
                }
                out.push(Token::QuotedSheet(s));
            }
            '#' => {
                let start = i;
                i += 1;
                while i < chars.len()
                    && (chars[i].is_ascii_alphanumeric()
                        || chars[i] == '/'
                        || chars[i] == '!'
                        || chars[i] == '?')
                {
                    let c = chars[i];
                    i += 1;
                    if c == '!' || c == '?' {
                        break;
                    }
                }
                let code: String = chars[start..i].iter().collect();
                let err = CalcError::from_code(&code).ok_or(CalcError::Name)?;
                out.push(Token::Error(err));
            }
            c if c.is_ascii_digit() || c == '.' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                    i += 1;
                    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                        i += 1;
                    }
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let raw: String = chars[start..i].iter().collect();
                let n = raw.parse::<f64>().map_err(|_| CalcError::Value)?;
                out.push(Token::Number(n));
            }
            c if c.is_alphabetic() || c == '_' || c == '$' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric()
                        || chars[i] == '_'
                        || chars[i] == '$'
                        || chars[i] == '.')
                {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                match word.to_ascii_uppercase().as_str() {
                    "TRUE" => out.push(Token::Bool(true)),
                    "FALSE" => out.push(Token::Bool(false)),
                    _ => out.push(Token::Ident(word)),
                }
            }
            _ => return Err(CalcError::Value),
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
enum Expr {
    Literal(CellValue),
    CellRef {
        sheet: Option<String>,
        row: u32,
        col: u32,
    },
    RangeRef {
        sheet: Option<String>,
        r1: u32,
        c1: u32,
        r2: u32,
        c2: u32,
    },
    NameRef(String),
    SheetNameRef {
        sheet: String,
        name: String,
    },
    StructRef {
        table: String,
        spec: String,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Plus,
    Neg,
    Percent,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let t = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(t)
        } else {
            None
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, CalcError> {
        self.parse_comparison()
    }

    fn parse_comparison(&mut self) -> Result<Expr, CalcError> {
        let mut left = self.parse_concat()?;
        while let Some(tok) = self.peek() {
            let op = match tok {
                Token::Eq => BinOp::Eq,
                Token::Ne => BinOp::Ne,
                Token::Lt => BinOp::Lt,
                Token::Le => BinOp::Le,
                Token::Gt => BinOp::Gt,
                Token::Ge => BinOp::Ge,
                _ => break,
            };
            self.next();
            let right = self.parse_concat()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_concat(&mut self) -> Result<Expr, CalcError> {
        let mut left = self.parse_add_sub()?;
        while matches!(self.peek(), Some(Token::Amp)) {
            self.next();
            let right = self.parse_add_sub()?;
            left = Expr::Binary {
                op: BinOp::Concat,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add_sub(&mut self) -> Result<Expr, CalcError> {
        let mut left = self.parse_mul_div()?;
        while let Some(tok) = self.peek() {
            let op = match tok {
                Token::Plus => BinOp::Add,
                Token::Minus => BinOp::Sub,
                _ => break,
            };
            self.next();
            let right = self.parse_mul_div()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul_div(&mut self) -> Result<Expr, CalcError> {
        let mut left = self.parse_power()?;
        while let Some(tok) = self.peek() {
            let op = match tok {
                Token::Star => BinOp::Mul,
                Token::Slash => BinOp::Div,
                _ => break,
            };
            self.next();
            let right = self.parse_power()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, CalcError> {
        let mut left = self.parse_unary()?;
        while matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let right = self.parse_unary()?;
            left = Expr::Binary {
                op: BinOp::Pow,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, CalcError> {
        if matches!(self.peek(), Some(Token::Plus)) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Plus,
                expr: Box::new(inner),
            });
        }
        if matches!(self.peek(), Some(Token::Minus)) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(inner),
            });
        }
        let mut expr = self.parse_primary()?;
        while matches!(self.peek(), Some(Token::Percent)) {
            self.next();
            expr = Expr::Unary {
                op: UnaryOp::Percent,
                expr: Box::new(expr),
            };
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, CalcError> {
        let tok = self.next().ok_or(CalcError::Value)?;
        match tok {
            Token::Number(n) => Ok(Expr::Literal(CellValue::Number(n))),
            Token::String(s) => Ok(Expr::Literal(CellValue::String(s))),
            Token::Bool(b) => Ok(Expr::Literal(CellValue::Bool(b))),
            Token::Error(e) => Ok(Expr::Literal(CellValue::Error(e))),
            Token::LParen => {
                let inner = self.parse_expr()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return Err(CalcError::Value);
                }
                Ok(inner)
            }
            Token::QuotedSheet(sheet_name) => {
                if !matches!(self.next(), Some(Token::Bang)) {
                    return Err(CalcError::Ref);
                }
                self.parse_ref_after_sheet(Some(sheet_name))
            }
            Token::Ident(ident) => {
                if matches!(self.peek(), Some(Token::Bang)) {
                    self.next();
                    return self.parse_ref_after_sheet(Some(ident));
                }
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.next();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Token::RParen)) {
                        loop {
                            if matches!(self.peek(), Some(Token::Comma | Token::RParen)) {
                                args.push(Expr::Literal(CellValue::Empty));
                            } else {
                                args.push(self.parse_expr()?);
                            }
                            if matches!(self.peek(), Some(Token::Comma)) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.next(), Some(Token::RParen)) {
                        return Err(CalcError::Value);
                    }
                    return Ok(Expr::Call {
                        name: ident.to_ascii_uppercase(),
                        args,
                    });
                }
                self.parse_ref_from_ident(None, &ident)
            }
            _ => Err(CalcError::Value),
        }
    }

    fn parse_ref_after_sheet(&mut self, sheet: Option<String>) -> Result<Expr, CalcError> {
        match self.next() {
            Some(Token::Ident(ident)) => self.parse_ref_from_ident(sheet, &ident),
            _ => Err(CalcError::Ref),
        }
    }

    fn parse_ref_from_ident(
        &mut self,
        sheet: Option<String>,
        ident: &str,
    ) -> Result<Expr, CalcError> {
        if sheet.is_none()
            && let Some(Token::StructSpec(spec)) = self.peek().cloned()
        {
            self.next();
            return Ok(Expr::StructRef {
                table: ident.to_owned(),
                spec,
            });
        }
        if let Some((r1, c1)) = parse_cell_address(ident) {
            if matches!(self.peek(), Some(Token::Colon)) {
                self.next();
                let end_ident = match self.next() {
                    Some(Token::Ident(s)) => s,
                    _ => return Err(CalcError::Ref),
                };
                let (r2, c2) = parse_cell_address(&end_ident).ok_or(CalcError::Ref)?;
                Ok(Expr::RangeRef {
                    sheet,
                    r1: r1.min(r2),
                    c1: c1.min(c2),
                    r2: r1.max(r2),
                    c2: c1.max(c2),
                })
            } else {
                Ok(Expr::CellRef {
                    sheet,
                    row: r1,
                    col: c1,
                })
            }
        } else if let Some(sh) = sheet {
            Ok(Expr::SheetNameRef {
                sheet: sh,
                name: ident.to_owned(),
            })
        } else {
            Ok(Expr::NameRef(ident.to_owned()))
        }
    }
}

// =========================================================================
// Evaluator
// =========================================================================

struct EngineState {
    date_system: DateSystem,
    fixed_clock_serial: Option<i64>,
    sheet_ids: HashMap<String, usize>,
    sheet_cells: Vec<HashMap<(u32, u32), CalcCellInput>>,
    sheet_hidden_rows: HashMap<String, HashSet<u32>>,
    sheet_filtered_rows: HashMap<String, HashSet<u32>>,
    named_ranges: Vec<CalcNamedRange>,
    tables: Vec<CalcTableDef>,
    cache: HashMap<(usize, u32, u32), CellValue>,
    spill_values: HashMap<(usize, u32, u32), (CellValue, String)>,
    visiting: HashSet<(usize, u32, u32)>,
    visiting_names: HashSet<String>,
    local_bindings: Vec<HashMap<String, ArrayVal>>,
    current_row: u32,
    cycles: Vec<String>,
}

impl EngineState {
    fn resolve_named_range(
        &self,
        scope_sheet: Option<&str>,
        name: &str,
    ) -> Option<(String, String)> {
        if let Some(sh) = scope_sheet
            && let Some(nr) = self.named_ranges.iter().find(|n| {
                n.name.eq_ignore_ascii_case(name)
                    && n.scope_sheet
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(sh))
            })
        {
            return Some((sh.to_owned(), nr.ref_expr.clone()));
        }
        self.named_ranges
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name) && n.scope_sheet.is_none())
            .map(|nr| (scope_sheet.unwrap_or("").to_owned(), nr.ref_expr.clone()))
    }

    fn resolve_struct_ref(&self, table_name: &str, spec: &str) -> Result<Expr, CalcError> {
        let table = self
            .tables
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(table_name))
            .ok_or(CalcError::Name)?;
        let inner = spec
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or(CalcError::Ref)?
            .trim();
        let data_r1 = if table.has_header {
            table.r1.saturating_add(1).min(table.r2)
        } else {
            table.r1
        };
        let find_col = |col_name: &str| -> Result<u32, CalcError> {
            let trimmed = col_name
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']');
            table
                .columns
                .iter()
                .position(|c| c.eq_ignore_ascii_case(trimmed))
                .map(|idx| table.c1 + idx as u32)
                .ok_or(CalcError::Ref)
        };

        if inner.eq_ignore_ascii_case("#All") {
            return Ok(Expr::RangeRef {
                sheet: Some(table.sheet.clone()),
                r1: table.r1,
                c1: table.c1,
                r2: table.r2,
                c2: table.c2,
            });
        }
        if inner.eq_ignore_ascii_case("#Data") {
            return Ok(Expr::RangeRef {
                sheet: Some(table.sheet.clone()),
                r1: data_r1,
                c1: table.c1,
                r2: table.r2,
                c2: table.c2,
            });
        }
        if inner.eq_ignore_ascii_case("#Headers") {
            if !table.has_header {
                return Err(CalcError::Ref);
            }
            return Ok(Expr::RangeRef {
                sheet: Some(table.sheet.clone()),
                r1: table.r1,
                c1: table.c1,
                r2: table.r1,
                c2: table.c2,
            });
        }
        if let Some(col_name) = inner.strip_prefix('@') {
            let col_idx = find_col(col_name)?;
            if self.current_row < data_r1 || self.current_row > table.r2 {
                return Err(CalcError::Value);
            }
            return Ok(Expr::CellRef {
                sheet: Some(table.sheet.clone()),
                row: self.current_row,
                col: col_idx,
            });
        }
        if inner.starts_with('[') && inner.contains("],[") {
            let parts: Vec<&str> = inner.split("],[").collect();
            if parts.len() == 2 {
                let sec = parts[0].trim_start_matches('[').trim();
                let col_idx = find_col(parts[1].trim_end_matches(']'))?;
                if sec.eq_ignore_ascii_case("#This Row") {
                    if self.current_row < data_r1 || self.current_row > table.r2 {
                        return Err(CalcError::Value);
                    }
                    return Ok(Expr::CellRef {
                        sheet: Some(table.sheet.clone()),
                        row: self.current_row,
                        col: col_idx,
                    });
                }
                let (r1, r2) = if sec.eq_ignore_ascii_case("#All") {
                    (table.r1, table.r2)
                } else if sec.eq_ignore_ascii_case("#Headers") {
                    if !table.has_header {
                        return Err(CalcError::Ref);
                    }
                    (table.r1, table.r1)
                } else if sec.eq_ignore_ascii_case("#Data") {
                    (data_r1, table.r2)
                } else {
                    return Err(CalcError::Ref);
                };
                return Ok(Expr::RangeRef {
                    sheet: Some(table.sheet.clone()),
                    r1,
                    c1: col_idx,
                    r2,
                    c2: col_idx,
                });
            }
        }
        // Simple column reference: Table[ColumnName] -> data rows of that column
        let col_idx = find_col(inner)?;
        Ok(Expr::RangeRef {
            sheet: Some(table.sheet.clone()),
            r1: data_r1,
            c1: col_idx,
            r2: table.r2,
            c2: col_idx,
        })
    }

    fn eval_cell(&mut self, sheet: &str, row: u32, col: u32) -> CellValue {
        let Some(&sid) = self.sheet_ids.get(sheet) else {
            return CellValue::Error(CalcError::Ref);
        };
        let key = (sid, row, col);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }

        // Fast path without heap clones or visiting-set churn for empty / non-formula cells
        let parsed_formula_or_val: Result<Expr, CellValue> =
            match self.sheet_cells[sid].get(&(row, col)) {
                None => {
                    return self
                        .spill_values
                        .get(&key)
                        .map(|(sv, _)| sv.clone())
                        .unwrap_or(CellValue::Empty);
                }
                Some(c) => {
                    if let Some(formula) = c.formula.as_deref() {
                        let trimmed = formula.trim();
                        let body = trimmed.strip_prefix('=').unwrap_or(trimmed);
                        match parse_formula_expr(body) {
                            Ok(expr) => Ok(expr),
                            Err(e) => Err(CellValue::Error(e)),
                        }
                    } else {
                        let val = if let Some(ref v) = c.value {
                            v.clone()
                        } else if let Some(raw) = c.raw.as_deref() {
                            parse_literal_raw(raw)
                        } else {
                            CellValue::Empty
                        };
                        self.cache.insert(key, val.clone());
                        return val;
                    }
                }
            };

        if !self.visiting.insert(key) {
            let cyc = format!("{}!{}", sheet, format_cell_address(row, col));
            if !self.cycles.contains(&cyc) {
                self.cycles.push(cyc);
            }
            return CellValue::Error(CalcError::Ref);
        }

        let prev_row = self.current_row;
        self.current_row = row;

        let result = match parsed_formula_or_val {
            Ok(expr) => self.eval_expr(sheet, &expr),
            Err(err_val) => err_val,
        };

        self.current_row = prev_row;
        self.visiting.remove(&key);
        self.cache.insert(key, result.clone());
        result
    }

    fn eval_expr(&mut self, current_sheet: &str, expr: &Expr) -> CellValue {
        match expr {
            Expr::Literal(v) => v.clone(),
            Expr::CellRef { sheet, row, col } => {
                let target = sheet.as_deref().unwrap_or(current_sheet);
                self.eval_cell(target, *row, *col)
            }
            Expr::RangeRef { .. } => CellValue::Error(CalcError::Value),
            Expr::NameRef(name) => {
                let key = name.to_ascii_uppercase();
                for frame in self.local_bindings.iter().rev() {
                    if let Some(arr) = frame.get(&key) {
                        return arr.data.first().cloned().unwrap_or(CellValue::Empty);
                    }
                }
                self.eval_named_expr(current_sheet, Some(current_sheet), name)
            }
            Expr::SheetNameRef { sheet, name } => {
                self.eval_named_expr(sheet, Some(sheet.as_str()), name)
            }
            Expr::StructRef { table, spec } => match self.resolve_struct_ref(table, spec) {
                Ok(resolved) => self.eval_expr(current_sheet, &resolved),
                Err(e) => CellValue::Error(e),
            },
            Expr::Unary { op, expr } => {
                let v = self.eval_expr(current_sheet, expr);
                match v.to_number() {
                    Err(e) => CellValue::Error(e),
                    Ok(n) => match op {
                        UnaryOp::Plus => CellValue::Number(n),
                        UnaryOp::Neg => CellValue::Number(-n),
                        UnaryOp::Percent => CellValue::Number(n / 100.0),
                    },
                }
            }
            Expr::Binary { op, left, right } => {
                let lv = self.eval_expr(current_sheet, left);
                if let CellValue::Error(e) = lv {
                    return CellValue::Error(e);
                }
                let rv = self.eval_expr(current_sheet, right);
                if let CellValue::Error(e) = rv {
                    return CellValue::Error(e);
                }
                match op {
                    BinOp::Concat => match (lv.to_text(), rv.to_text()) {
                        (Ok(a), Ok(b)) => CellValue::String(format!("{a}{b}")),
                        (Err(e), _) | (_, Err(e)) => CellValue::Error(e),
                    },
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => {
                        let (a, b) = match (lv.to_number(), rv.to_number()) {
                            (Ok(a), Ok(b)) => (a, b),
                            (Err(e), _) | (_, Err(e)) => return CellValue::Error(e),
                        };
                        let res = match op {
                            BinOp::Add => a + b,
                            BinOp::Sub => a - b,
                            BinOp::Mul => a * b,
                            BinOp::Div => {
                                if b == 0.0 {
                                    return CellValue::Error(CalcError::Div0);
                                }
                                a / b
                            }
                            BinOp::Pow => a.powf(b),
                            _ => unreachable!(),
                        };
                        if !res.is_finite() {
                            CellValue::Error(CalcError::Num)
                        } else {
                            CellValue::Number(res)
                        }
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let cmp = compare_cell_values(&lv, &rv);
                        let matched = match op {
                            BinOp::Eq => cmp == 0,
                            BinOp::Ne => cmp != 0,
                            BinOp::Lt => cmp < 0,
                            BinOp::Le => cmp <= 0,
                            BinOp::Gt => cmp > 0,
                            BinOp::Ge => cmp >= 0,
                            _ => unreachable!(),
                        };
                        CellValue::Bool(matched)
                    }
                }
            }
            Expr::Call { name, args } => self.eval_function(current_sheet, name, args),
        }
    }

    fn eval_named_expr(
        &mut self,
        current_sheet: &str,
        scope_sheet: Option<&str>,
        name: &str,
    ) -> CellValue {
        let Some((eval_sheet, ref_expr)) = self.resolve_named_range(scope_sheet, name) else {
            return CellValue::Error(CalcError::Name);
        };
        let norm_key = format!("NAME:{}", name.to_ascii_uppercase());
        if !self.visiting_names.insert(norm_key.clone()) {
            if !self.cycles.contains(&norm_key) {
                self.cycles.push(norm_key);
            }
            return CellValue::Error(CalcError::Ref);
        }
        let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
        let target_sheet = if eval_sheet.is_empty() {
            current_sheet
        } else {
            eval_sheet.as_str()
        };
        let res = match parse_formula_expr(body) {
            Ok(parsed) => self.eval_expr(target_sheet, &parsed),
            Err(e) => CellValue::Error(e),
        };
        self.visiting_names.remove(&norm_key);
        res
    }

    fn collect_arg_values(&mut self, current_sheet: &str, expr: &Expr) -> Vec<CellValue> {
        match expr {
            Expr::RangeRef {
                sheet,
                r1,
                c1,
                r2,
                c2,
            } => {
                let target = sheet.as_deref().unwrap_or(current_sheet);
                let mut vals = Vec::new();
                for r in *r1..=*r2 {
                    for c in *c1..=*c2 {
                        vals.push(self.eval_cell(target, r, c));
                    }
                }
                vals
            }
            Expr::NameRef(name) => {
                let key = name.to_ascii_uppercase();
                for frame in self.local_bindings.iter().rev() {
                    if let Some(arr) = frame.get(&key) {
                        return arr.data.clone();
                    }
                }
                self.collect_named_values(current_sheet, Some(current_sheet), name)
            }
            Expr::SheetNameRef { sheet, name } => {
                self.collect_named_values(sheet, Some(sheet.as_str()), name)
            }
            Expr::StructRef { table, spec } => match self.resolve_struct_ref(table, spec) {
                Ok(resolved) => self.collect_arg_values(current_sheet, &resolved),
                Err(e) => vec![CellValue::Error(e)],
            },
            Expr::Call { name, .. }
                if matches!(
                    name.as_str(),
                    "FILTER" | "SORT" | "UNIQUE" | "SEQUENCE" | "LET" | "XLOOKUP" | "INDEX"
                ) =>
            {
                match self.eval_to_array(current_sheet, expr) {
                    Ok(arr) => arr.data,
                    Err(e) => vec![CellValue::Error(e)],
                }
            }
            _ => vec![self.eval_expr(current_sheet, expr)],
        }
    }

    fn collect_named_values(
        &mut self,
        current_sheet: &str,
        scope_sheet: Option<&str>,
        name: &str,
    ) -> Vec<CellValue> {
        let Some((eval_sheet, ref_expr)) = self.resolve_named_range(scope_sheet, name) else {
            return vec![CellValue::Error(CalcError::Name)];
        };
        let norm_key = format!("NAME:{}", name.to_ascii_uppercase());
        if !self.visiting_names.insert(norm_key.clone()) {
            if !self.cycles.contains(&norm_key) {
                self.cycles.push(norm_key);
            }
            return vec![CellValue::Error(CalcError::Ref)];
        }
        let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
        let target_sheet = if eval_sheet.is_empty() {
            current_sheet
        } else {
            eval_sheet.as_str()
        };
        let vals = match parse_formula_expr(body) {
            Ok(parsed) => self.collect_arg_values(target_sheet, &parsed),
            Err(e) => vec![CellValue::Error(e)],
        };
        self.visiting_names.remove(&norm_key);
        vals
    }

    fn collect_subtotal_values(
        &mut self,
        current_sheet: &str,
        expr: &Expr,
        ignore_hidden: bool,
        out: &mut Vec<CellValue>,
    ) {
        match expr {
            Expr::RangeRef {
                sheet,
                r1,
                c1,
                r2,
                c2,
            } => {
                let target = sheet.as_deref().unwrap_or(current_sheet);
                let hidden = self
                    .sheet_hidden_rows
                    .get(target)
                    .cloned()
                    .unwrap_or_default();
                let filtered = self
                    .sheet_filtered_rows
                    .get(target)
                    .cloned()
                    .unwrap_or_default();
                for r in *r1..=*r2 {
                    if filtered.contains(&r) || (ignore_hidden && hidden.contains(&r)) {
                        continue;
                    }
                    for c in *c1..=*c2 {
                        let is_nested_subtotal = self
                            .sheet_ids
                            .get(target)
                            .and_then(|&sid| self.sheet_cells[sid].get(&(r, c)))
                            .and_then(|cell| cell.formula.as_deref())
                            .is_some_and(|f| {
                                f.trim()
                                    .trim_start_matches('=')
                                    .trim_start()
                                    .to_ascii_uppercase()
                                    .starts_with("SUBTOTAL(")
                            });
                        if is_nested_subtotal {
                            continue;
                        }
                        out.push(self.eval_cell(target, r, c));
                    }
                }
            }
            Expr::NameRef(name) => {
                let key = name.to_ascii_uppercase();
                for frame in self.local_bindings.iter().rev() {
                    if let Some(arr) = frame.get(&key) {
                        out.extend(arr.data.iter().cloned());
                        return;
                    }
                }
                if let Some((eval_sh, ref_expr)) =
                    self.resolve_named_range(Some(current_sheet), name)
                {
                    let norm_key = format!("NAME:{key}");
                    if !self.visiting_names.insert(norm_key.clone()) {
                        if !self.cycles.contains(&norm_key) {
                            self.cycles.push(norm_key);
                        }
                        out.push(CellValue::Error(CalcError::Ref));
                        return;
                    }
                    let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
                    let sh = if eval_sh.is_empty() {
                        current_sheet
                    } else {
                        eval_sh.as_str()
                    };
                    if let Ok(parsed) = parse_formula_expr(body) {
                        self.collect_subtotal_values(sh, &parsed, ignore_hidden, out);
                    }
                    self.visiting_names.remove(&norm_key);
                }
            }
            Expr::StructRef { table, spec } => {
                if let Ok(resolved) = self.resolve_struct_ref(table, spec) {
                    self.collect_subtotal_values(current_sheet, &resolved, ignore_hidden, out);
                }
            }
            _ => out.push(self.eval_expr(current_sheet, expr)),
        }
    }

    fn eval_to_array(&mut self, current_sheet: &str, expr: &Expr) -> Result<ArrayVal, CalcError> {
        match expr {
            Expr::RangeRef {
                sheet,
                r1,
                c1,
                r2,
                c2,
            } => {
                let target = sheet.as_deref().unwrap_or(current_sheet);
                let rows = (*r2 - *r1 + 1) as usize;
                let cols = (*c2 - *c1 + 1) as usize;
                let mut data = Vec::with_capacity(rows * cols);
                for r in *r1..=*r2 {
                    for c in *c1..=*c2 {
                        data.push(self.eval_cell(target, r, c));
                    }
                }
                Ok(ArrayVal { rows, cols, data })
            }
            Expr::NameRef(name) => {
                let key = name.to_ascii_uppercase();
                for frame in self.local_bindings.iter().rev() {
                    if let Some(arr) = frame.get(&key) {
                        return Ok(arr.clone());
                    }
                }
                let Some((eval_sh, ref_expr)) = self.resolve_named_range(Some(current_sheet), name)
                else {
                    return Err(CalcError::Name);
                };
                let norm_key = format!("NAME:{key}");
                if !self.visiting_names.insert(norm_key.clone()) {
                    if !self.cycles.contains(&norm_key) {
                        self.cycles.push(norm_key);
                    }
                    return Err(CalcError::Ref);
                }
                let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
                let sh = if eval_sh.is_empty() {
                    current_sheet
                } else {
                    eval_sh.as_str()
                };
                let res =
                    parse_formula_expr(body).and_then(|parsed| self.eval_to_array(sh, &parsed));
                self.visiting_names.remove(&norm_key);
                res
            }
            Expr::SheetNameRef { sheet, name } => {
                let Some((eval_sh, ref_expr)) =
                    self.resolve_named_range(Some(sheet.as_str()), name)
                else {
                    return Err(CalcError::Name);
                };
                let norm_key = format!("NAME:{}", name.to_ascii_uppercase());
                if !self.visiting_names.insert(norm_key.clone()) {
                    if !self.cycles.contains(&norm_key) {
                        self.cycles.push(norm_key);
                    }
                    return Err(CalcError::Ref);
                }
                let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
                let sh = if eval_sh.is_empty() {
                    sheet.as_str()
                } else {
                    eval_sh.as_str()
                };
                let res =
                    parse_formula_expr(body).and_then(|parsed| self.eval_to_array(sh, &parsed));
                self.visiting_names.remove(&norm_key);
                res
            }
            Expr::StructRef { table, spec } => {
                let resolved = self.resolve_struct_ref(table, spec)?;
                self.eval_to_array(current_sheet, &resolved)
            }
            Expr::Unary { op, expr } => {
                let arr = self.eval_to_array(current_sheet, expr)?;
                let data = arr
                    .data
                    .into_iter()
                    .map(|v| match v.to_number() {
                        Err(e) => CellValue::Error(e),
                        Ok(n) => match op {
                            UnaryOp::Plus => CellValue::Number(n),
                            UnaryOp::Neg => CellValue::Number(-n),
                            UnaryOp::Percent => CellValue::Number(n / 100.0),
                        },
                    })
                    .collect();
                Ok(ArrayVal {
                    rows: arr.rows,
                    cols: arr.cols,
                    data,
                })
            }
            Expr::Binary { op, left, right } => {
                let la = self.eval_to_array(current_sheet, left)?;
                let ra = self.eval_to_array(current_sheet, right)?;
                let rows = la.rows.max(ra.rows);
                let cols = la.cols.max(ra.cols);
                let valid = (la.rows == rows || la.rows == 1)
                    && (la.cols == cols || la.cols == 1)
                    && (ra.rows == rows || ra.rows == 1)
                    && (ra.cols == cols || ra.cols == 1);
                if !valid {
                    return Err(CalcError::Value);
                }
                let mut data = Vec::with_capacity(rows * cols);
                for r in 0..rows {
                    for c in 0..cols {
                        let lv = &la.data[(r % la.rows) * la.cols + (c % la.cols)];
                        let rv = &ra.data[(r % ra.rows) * ra.cols + (c % ra.cols)];
                        data.push(eval_binary_scalar(*op, lv, rv));
                    }
                }
                Ok(ArrayVal { rows, cols, data })
            }
            Expr::Call { name, args } => self.eval_function_array(current_sheet, name, args),
            _ => Ok(ArrayVal {
                rows: 1,
                cols: 1,
                data: vec![self.eval_expr(current_sheet, expr)],
            }),
        }
    }

    fn eval_function_array(
        &mut self,
        current_sheet: &str,
        name: &str,
        args: &[Expr],
    ) -> Result<ArrayVal, CalcError> {
        match name {
            "FILTER" => self.fn_filter(current_sheet, args),
            "SORT" => self.fn_sort(current_sheet, args),
            "UNIQUE" => self.fn_unique(current_sheet, args),
            "SEQUENCE" => self.fn_sequence(current_sheet, args),
            "XLOOKUP" => self.fn_xlookup(current_sheet, args),
            "INDEX" => self.fn_index(current_sheet, args),
            "LET" => self.fn_let(current_sheet, args),
            _ => Ok(ArrayVal {
                rows: 1,
                cols: 1,
                data: vec![self.eval_function(current_sheet, name, args)],
            }),
        }
    }

    fn fn_xlookup(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.len() < 3 || args.len() > 6 {
            return Err(CalcError::Value);
        }
        let lookup_val = self.eval_expr(current_sheet, &args[0]);
        if let CellValue::Error(e) = lookup_val {
            return Err(e);
        }
        let lookup_arr = self.eval_to_array(current_sheet, &args[1])?;
        let return_arr = self.eval_to_array(current_sheet, &args[2])?;
        let match_mode = if args.len() >= 5 {
            self.eval_expr(current_sheet, &args[4]).to_number()?.trunc() as i32
        } else {
            0
        };
        let search_mode = if args.len() >= 6 {
            self.eval_expr(current_sheet, &args[5]).to_number()?.trunc() as i32
        } else {
            1
        };

        let vertical = lookup_arr.rows >= lookup_arr.cols;
        let len = if vertical {
            lookup_arr.rows
        } else {
            lookup_arr.cols
        };
        if (vertical && return_arr.rows != len) || (!vertical && return_arr.cols != len) {
            return Err(CalcError::Value);
        }

        let indices: Vec<usize> = if search_mode == -1 {
            (0..len).rev().collect()
        } else {
            (0..len).collect()
        };

        let mut found_idx: Option<usize> = None;
        if match_mode == 0 {
            for idx in indices {
                let cand = &lookup_arr.data[idx];
                if compare_cell_values(cand, &lookup_val) == 0
                    && !matches!(cand, CellValue::Error(_))
                {
                    found_idx = Some(idx);
                    break;
                }
            }
        } else if match_mode == 2 {
            let pat = lookup_val.to_text()?;
            for idx in indices {
                if let Ok(t) = lookup_arr.data[idx].to_text()
                    && wildcard_match(&pat, &t)
                {
                    found_idx = Some(idx);
                    break;
                }
            }
        } else if match_mode == -1 || match_mode == 1 {
            let mut best: Option<(usize, &CellValue)> = None;
            for idx in indices {
                let cand = &lookup_arr.data[idx];
                if matches!(cand, CellValue::Error(_) | CellValue::Empty) {
                    continue;
                }
                let cmp = compare_cell_values(cand, &lookup_val);
                if cmp == 0 {
                    best = Some((idx, cand));
                    break;
                }
                if match_mode == -1 && cmp < 0 {
                    if best.is_none_or(|(_, bv)| compare_cell_values(cand, bv) > 0) {
                        best = Some((idx, cand));
                    }
                } else if match_mode == 1
                    && cmp > 0
                    && best.is_none_or(|(_, bv)| compare_cell_values(cand, bv) < 0)
                {
                    best = Some((idx, cand));
                }
            }
            found_idx = best.map(|(i, _)| i);
        } else {
            return Err(CalcError::Value);
        }

        match found_idx {
            Some(idx) => {
                if vertical {
                    let row_start = idx * return_arr.cols;
                    let data = return_arr.data[row_start..row_start + return_arr.cols].to_vec();
                    Ok(ArrayVal {
                        rows: 1,
                        cols: return_arr.cols,
                        data,
                    })
                } else {
                    let mut data = Vec::with_capacity(return_arr.rows);
                    for r in 0..return_arr.rows {
                        data.push(return_arr.data[r * return_arr.cols + idx].clone());
                    }
                    Ok(ArrayVal {
                        rows: return_arr.rows,
                        cols: 1,
                        data,
                    })
                }
            }
            None => {
                if args.len() >= 4 {
                    Ok(ArrayVal {
                        rows: 1,
                        cols: 1,
                        data: vec![self.eval_expr(current_sheet, &args[3])],
                    })
                } else {
                    Err(CalcError::Na)
                }
            }
        }
    }

    fn fn_vlookup(&mut self, current_sheet: &str, args: &[Expr]) -> CellValue {
        if args.len() < 3 || args.len() > 4 {
            return CellValue::Error(CalcError::Value);
        }
        let lookup_val = self.eval_expr(current_sheet, &args[0]);
        if let CellValue::Error(e) = lookup_val {
            return CellValue::Error(e);
        }
        let table = match self.eval_to_array(current_sheet, &args[1]) {
            Ok(a) => a,
            Err(e) => return CellValue::Error(e),
        };
        let col_idx = match self.eval_expr(current_sheet, &args[2]).to_number() {
            Ok(n) => n.trunc() as i32,
            Err(e) => return CellValue::Error(e),
        };
        if col_idx < 1 {
            return CellValue::Error(CalcError::Value);
        }
        let col_u = (col_idx - 1) as usize;
        if col_u >= table.cols {
            return CellValue::Error(CalcError::Ref);
        }
        let approx = if args.len() == 4 {
            match self.eval_expr(current_sheet, &args[3]).to_bool() {
                Ok(b) => b,
                Err(e) => return CellValue::Error(e),
            }
        } else {
            true
        };

        if !approx {
            for r in 0..table.rows {
                let key = &table.data[r * table.cols];
                if !matches!(key, CellValue::Error(_)) && compare_cell_values(key, &lookup_val) == 0
                {
                    return table.data[r * table.cols + col_u].clone();
                }
            }
            CellValue::Error(CalcError::Na)
        } else {
            let mut matched_row: Option<usize> = None;
            for r in 0..table.rows {
                let key = &table.data[r * table.cols];
                if matches!(key, CellValue::Error(_) | CellValue::Empty) {
                    continue;
                }
                let cmp = compare_cell_values(key, &lookup_val);
                if cmp <= 0 {
                    matched_row = Some(r);
                } else {
                    break;
                }
            }
            matched_row.map_or(CellValue::Error(CalcError::Na), |r| {
                table.data[r * table.cols + col_u].clone()
            })
        }
    }

    fn fn_match(&mut self, current_sheet: &str, args: &[Expr]) -> CellValue {
        if args.len() < 2 || args.len() > 3 {
            return CellValue::Error(CalcError::Value);
        }
        let lookup_val = self.eval_expr(current_sheet, &args[0]);
        if let CellValue::Error(e) = lookup_val {
            return CellValue::Error(e);
        }
        let arr = match self.eval_to_array(current_sheet, &args[1]) {
            Ok(a) => a,
            Err(e) => return CellValue::Error(e),
        };
        if arr.rows > 1 && arr.cols > 1 {
            return CellValue::Error(CalcError::Na);
        }
        let match_type = if args.len() == 3 {
            match self.eval_expr(current_sheet, &args[2]).to_number() {
                Ok(n) => n.trunc() as i32,
                Err(e) => return CellValue::Error(e),
            }
        } else {
            1
        };

        if match_type == 0 {
            for (idx, item) in arr.data.iter().enumerate() {
                if matches!(item, CellValue::Error(_)) {
                    continue;
                }
                if let (CellValue::String(pat), CellValue::String(txt)) = (&lookup_val, item)
                    && (pat.contains('*') || pat.contains('?'))
                {
                    if wildcard_match(pat, txt) {
                        return CellValue::Number((idx + 1) as f64);
                    }
                    continue;
                }
                if compare_cell_values(item, &lookup_val) == 0 {
                    return CellValue::Number((idx + 1) as f64);
                }
            }
            CellValue::Error(CalcError::Na)
        } else if match_type > 0 {
            let mut best: Option<usize> = None;
            for (idx, item) in arr.data.iter().enumerate() {
                if matches!(item, CellValue::Error(_) | CellValue::Empty) {
                    continue;
                }
                if compare_cell_values(item, &lookup_val) <= 0 {
                    best = Some(idx);
                } else {
                    break;
                }
            }
            best.map_or(CellValue::Error(CalcError::Na), |i| {
                CellValue::Number((i + 1) as f64)
            })
        } else {
            let mut best: Option<usize> = None;
            for (idx, item) in arr.data.iter().enumerate() {
                if matches!(item, CellValue::Error(_) | CellValue::Empty) {
                    continue;
                }
                if compare_cell_values(item, &lookup_val) >= 0 {
                    best = Some(idx);
                } else {
                    break;
                }
            }
            best.map_or(CellValue::Error(CalcError::Na), |i| {
                CellValue::Number((i + 1) as f64)
            })
        }
    }

    fn fn_index(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.len() < 2 || args.len() > 3 {
            return Err(CalcError::Value);
        }
        let arr = self.eval_to_array(current_sheet, &args[0])?;
        let r_num = self.eval_expr(current_sheet, &args[1]).to_number()?.trunc() as i32;
        if r_num < 0 {
            return Err(CalcError::Value);
        }
        if args.len() == 2 {
            if arr.rows == 1 {
                let c = r_num as usize;
                if c == 0 {
                    return Ok(arr);
                }
                if c > arr.cols {
                    return Err(CalcError::Ref);
                }
                return Ok(ArrayVal {
                    rows: 1,
                    cols: 1,
                    data: vec![arr.data[c - 1].clone()],
                });
            }
            let r = r_num as usize;
            if r == 0 {
                return Ok(arr);
            }
            if r > arr.rows {
                return Err(CalcError::Ref);
            }
            let start = (r - 1) * arr.cols;
            return Ok(ArrayVal {
                rows: 1,
                cols: arr.cols,
                data: arr.data[start..start + arr.cols].to_vec(),
            });
        }
        let c_num = self.eval_expr(current_sheet, &args[2]).to_number()?.trunc() as i32;
        if c_num < 0 {
            return Err(CalcError::Value);
        }
        let r = r_num as usize;
        let c = c_num as usize;
        if r > arr.rows || c > arr.cols {
            return Err(CalcError::Ref);
        }
        if r == 0 && c == 0 {
            Ok(arr)
        } else if r == 0 {
            let data = (0..arr.rows)
                .map(|ri| arr.data[ri * arr.cols + (c - 1)].clone())
                .collect();
            Ok(ArrayVal {
                rows: arr.rows,
                cols: 1,
                data,
            })
        } else if c == 0 {
            let start = (r - 1) * arr.cols;
            Ok(ArrayVal {
                rows: 1,
                cols: arr.cols,
                data: arr.data[start..start + arr.cols].to_vec(),
            })
        } else {
            Ok(ArrayVal {
                rows: 1,
                cols: 1,
                data: vec![arr.data[(r - 1) * arr.cols + (c - 1)].clone()],
            })
        }
    }

    fn fn_filter(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.len() < 2 || args.len() > 3 {
            return Err(CalcError::Value);
        }
        let arr = self.eval_to_array(current_sheet, &args[0])?;
        let inc = self.eval_to_array(current_sheet, &args[1])?;
        if inc.rows == arr.rows && inc.cols == 1 {
            let mut out = Vec::new();
            let mut kept_rows = 0usize;
            for r in 0..arr.rows {
                let keep = match &inc.data[r] {
                    CellValue::Error(e) => return Err(*e),
                    v => v.to_bool().unwrap_or(false),
                };
                if keep {
                    kept_rows += 1;
                    out.extend_from_slice(&arr.data[r * arr.cols..(r + 1) * arr.cols]);
                }
            }
            if kept_rows == 0 {
                if args.len() == 3 {
                    return Ok(ArrayVal {
                        rows: 1,
                        cols: 1,
                        data: vec![self.eval_expr(current_sheet, &args[2])],
                    });
                }
                return Err(CalcError::Calc);
            }
            Ok(ArrayVal {
                rows: kept_rows,
                cols: arr.cols,
                data: out,
            })
        } else if inc.cols == arr.cols && inc.rows == 1 {
            let mut kept_cols = Vec::new();
            for (c, item) in inc.data.iter().enumerate().take(arr.cols) {
                let keep = match item {
                    CellValue::Error(e) => return Err(*e),
                    v => v.to_bool().unwrap_or(false),
                };
                if keep {
                    kept_cols.push(c);
                }
            }
            if kept_cols.is_empty() {
                if args.len() == 3 {
                    return Ok(ArrayVal {
                        rows: 1,
                        cols: 1,
                        data: vec![self.eval_expr(current_sheet, &args[2])],
                    });
                }
                return Err(CalcError::Calc);
            }
            let mut out = Vec::with_capacity(arr.rows * kept_cols.len());
            for r in 0..arr.rows {
                for &c in &kept_cols {
                    out.push(arr.data[r * arr.cols + c].clone());
                }
            }
            Ok(ArrayVal {
                rows: arr.rows,
                cols: kept_cols.len(),
                data: out,
            })
        } else {
            Err(CalcError::Value)
        }
    }

    fn fn_sort(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.is_empty() || args.len() > 4 {
            return Err(CalcError::Value);
        }
        let arr = self.eval_to_array(current_sheet, &args[0])?;
        let sort_idx = if args.len() >= 2 {
            self.eval_expr(current_sheet, &args[1]).to_number()?.trunc() as i32
        } else {
            1
        };
        let sort_order = if args.len() >= 3 {
            self.eval_expr(current_sheet, &args[2]).to_number()?.trunc() as i32
        } else {
            1
        };
        let by_col = if args.len() == 4 {
            self.eval_expr(current_sheet, &args[3]).to_bool()?
        } else {
            false
        };
        if sort_order != 1 && sort_order != -1 {
            return Err(CalcError::Value);
        }
        if !by_col {
            if sort_idx < 1 || (sort_idx as usize) > arr.cols {
                return Err(CalcError::Value);
            }
            let key_col = (sort_idx - 1) as usize;
            let mut rows_vec: Vec<Vec<CellValue>> = (0..arr.rows)
                .map(|r| arr.data[r * arr.cols..(r + 1) * arr.cols].to_vec())
                .collect();
            rows_vec.sort_by(|a, b| {
                let c = compare_cell_values(&a[key_col], &b[key_col]);
                let ord = c.cmp(&0);
                if sort_order < 0 { ord.reverse() } else { ord }
            });
            let data = rows_vec.into_iter().flatten().collect();
            Ok(ArrayVal {
                rows: arr.rows,
                cols: arr.cols,
                data,
            })
        } else {
            if sort_idx < 1 || (sort_idx as usize) > arr.rows {
                return Err(CalcError::Value);
            }
            let key_row = (sort_idx - 1) as usize;
            let mut col_indices: Vec<usize> = (0..arr.cols).collect();
            col_indices.sort_by(|&a, &b| {
                let c = compare_cell_values(
                    &arr.data[key_row * arr.cols + a],
                    &arr.data[key_row * arr.cols + b],
                );
                let ord = c.cmp(&0);
                if sort_order < 0 { ord.reverse() } else { ord }
            });
            let mut data = Vec::with_capacity(arr.data.len());
            for r in 0..arr.rows {
                for &c in &col_indices {
                    data.push(arr.data[r * arr.cols + c].clone());
                }
            }
            Ok(ArrayVal {
                rows: arr.rows,
                cols: arr.cols,
                data,
            })
        }
    }

    fn fn_unique(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.is_empty() || args.len() > 3 {
            return Err(CalcError::Value);
        }
        let arr = self.eval_to_array(current_sheet, &args[0])?;
        let by_col = if args.len() >= 2 {
            self.eval_expr(current_sheet, &args[1]).to_bool()?
        } else {
            false
        };
        let exactly_once = if args.len() == 3 {
            self.eval_expr(current_sheet, &args[2]).to_bool()?
        } else {
            false
        };
        let row_key = |row: &[CellValue]| -> String {
            row.iter()
                .map(|v| {
                    format!(
                        "{}:{}",
                        v.value_type_str(),
                        v.display_string().to_lowercase()
                    )
                })
                .collect::<Vec<_>>()
                .join("\x1f")
        };

        if !by_col {
            let rows_vec: Vec<Vec<CellValue>> = (0..arr.rows)
                .map(|r| arr.data[r * arr.cols..(r + 1) * arr.cols].to_vec())
                .collect();
            let mut counts: HashMap<String, usize> = HashMap::new();
            for r in &rows_vec {
                *counts.entry(row_key(r)).or_insert(0) += 1;
            }
            let mut seen = HashSet::new();
            let mut kept = Vec::new();
            for r in rows_vec {
                let k = row_key(&r);
                if exactly_once {
                    if counts.get(&k).copied().unwrap_or(0) == 1 {
                        kept.push(r);
                    }
                } else if seen.insert(k) {
                    kept.push(r);
                }
            }
            if kept.is_empty() {
                return Err(CalcError::Calc);
            }
            let rows = kept.len();
            let data = kept.into_iter().flatten().collect();
            Ok(ArrayVal {
                rows,
                cols: arr.cols,
                data,
            })
        } else {
            let cols_vec: Vec<Vec<CellValue>> = (0..arr.cols)
                .map(|c| {
                    (0..arr.rows)
                        .map(|r| arr.data[r * arr.cols + c].clone())
                        .collect()
                })
                .collect();
            let mut counts: HashMap<String, usize> = HashMap::new();
            for c in &cols_vec {
                *counts.entry(row_key(c)).or_insert(0) += 1;
            }
            let mut seen = HashSet::new();
            let mut kept = Vec::new();
            for c in cols_vec {
                let k = row_key(&c);
                if exactly_once {
                    if counts.get(&k).copied().unwrap_or(0) == 1 {
                        kept.push(c);
                    }
                } else if seen.insert(k) {
                    kept.push(c);
                }
            }
            if kept.is_empty() {
                return Err(CalcError::Calc);
            }
            let cols = kept.len();
            let mut data = Vec::with_capacity(arr.rows * cols);
            for r in 0..arr.rows {
                for c in &kept {
                    data.push(c[r].clone());
                }
            }
            Ok(ArrayVal {
                rows: arr.rows,
                cols,
                data,
            })
        }
    }

    fn fn_let(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.len() < 3 || args.len().is_multiple_of(2) {
            return Err(CalcError::Value);
        }
        self.local_bindings.push(HashMap::new());
        let pair_count = (args.len() - 1) / 2;
        for i in 0..pair_count {
            let var_name = match &args[i * 2] {
                Expr::NameRef(n) => n.to_ascii_uppercase(),
                _ => {
                    self.local_bindings.pop();
                    return Err(CalcError::Name);
                }
            };
            let val = match self.eval_to_array(current_sheet, &args[i * 2 + 1]) {
                Ok(v) => v,
                Err(e) => {
                    self.local_bindings.pop();
                    return Err(e);
                }
            };
            if let Some(frame) = self.local_bindings.last_mut() {
                frame.insert(var_name, val);
            }
        }
        let result = self.eval_to_array(current_sheet, &args[args.len() - 1]);
        self.local_bindings.pop();
        result
    }

    fn fn_sequence(&mut self, current_sheet: &str, args: &[Expr]) -> Result<ArrayVal, CalcError> {
        if args.is_empty() || args.len() > 4 {
            return Err(CalcError::Value);
        }
        let rows = self.eval_expr(current_sheet, &args[0]).to_number()?.trunc() as i64;
        let cols = if args.len() >= 2 {
            self.eval_expr(current_sheet, &args[1]).to_number()?.trunc() as i64
        } else {
            1
        };
        let start = if args.len() >= 3 {
            self.eval_expr(current_sheet, &args[2]).to_number()?
        } else {
            1.0
        };
        let step = if args.len() == 4 {
            self.eval_expr(current_sheet, &args[3]).to_number()?
        } else {
            1.0
        };
        if rows < 1 || cols < 1 || rows * cols > 10_000 {
            return Err(CalcError::Calc);
        }
        let (r_u, c_u) = (rows as usize, cols as usize);
        let mut data = Vec::with_capacity(r_u * c_u);
        for i in 0..(r_u * c_u) {
            data.push(CellValue::Number(start + (i as f64) * step));
        }
        Ok(ArrayVal {
            rows: r_u,
            cols: c_u,
            data,
        })
    }

    fn eval_date_serial(&mut self, current_sheet: &str, expr: &Expr) -> Result<i64, CalcError> {
        let v = self.eval_expr(current_sheet, expr);
        match v {
            CellValue::Number(n) => {
                let s = n.floor() as i64;
                if s < 0 { Err(CalcError::Num) } else { Ok(s) }
            }
            CellValue::String(ref s) => parse_iso_date_to_serial(s, self.date_system),
            CellValue::Empty => Ok(0),
            CellValue::Error(e) => Err(e),
            CellValue::Bool(_) => Err(CalcError::Value),
        }
    }

    fn collect_holiday_serials(
        &mut self,
        current_sheet: &str,
        expr: &Expr,
    ) -> Result<HashSet<i64>, CalcError> {
        let mut out = HashSet::new();
        for v in self.collect_arg_values(current_sheet, expr) {
            match v {
                CellValue::Empty => {}
                CellValue::Number(n) => {
                    out.insert(n.floor() as i64);
                }
                CellValue::String(ref s) if !s.trim().is_empty() => {
                    out.insert(parse_iso_date_to_serial(s, self.date_system)?);
                }
                CellValue::String(_) => {}
                CellValue::Error(e) => return Err(e),
                CellValue::Bool(_) => return Err(CalcError::Value),
            }
        }
        Ok(out)
    }

    fn eval_function(&mut self, current_sheet: &str, name: &str, args: &[Expr]) -> CellValue {
        match name {
            "SUM" => {
                let mut sum = 0.0;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Error(e) => return CellValue::Error(e),
                            CellValue::Number(n) => sum += n,
                            _ => {}
                        }
                    }
                }
                CellValue::Number(sum)
            }
            "AVERAGE" => {
                let mut sum = 0.0;
                let mut count = 0usize;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Error(e) => return CellValue::Error(e),
                            CellValue::Number(n) => {
                                sum += n;
                                count += 1;
                            }
                            _ => {}
                        }
                    }
                }
                if count == 0 {
                    CellValue::Error(CalcError::Div0)
                } else {
                    CellValue::Number(sum / count as f64)
                }
            }
            "MIN" => {
                let mut best: Option<f64> = None;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Error(e) => return CellValue::Error(e),
                            CellValue::Number(n) => {
                                best = Some(best.map_or(n, |b| b.min(n)));
                            }
                            _ => {}
                        }
                    }
                }
                CellValue::Number(best.unwrap_or(0.0))
            }
            "MAX" => {
                let mut best: Option<f64> = None;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Error(e) => return CellValue::Error(e),
                            CellValue::Number(n) => {
                                best = Some(best.map_or(n, |b| b.max(n)));
                            }
                            _ => {}
                        }
                    }
                }
                CellValue::Number(best.unwrap_or(0.0))
            }
            "COUNT" => {
                let mut count = 0usize;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        if matches!(v, CellValue::Number(_)) {
                            count += 1;
                        }
                    }
                }
                CellValue::Number(count as f64)
            }
            "COUNTA" => {
                let mut count = 0usize;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        if !matches!(v, CellValue::Empty) {
                            count += 1;
                        }
                    }
                }
                CellValue::Number(count as f64)
            }
            "ABS" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => CellValue::Number(n.abs()),
                    Err(e) => CellValue::Error(e),
                }
            }
            "ROUND" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let val = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n,
                    Err(e) => return CellValue::Error(e),
                };
                let digits = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                CellValue::Number(excel_round(val, digits))
            }
            "DATE" => {
                if args.len() != 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let y = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                let m = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                let d = match self.eval_expr(current_sheet, &args[2]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                match ymd_to_serial(y, m, d, self.date_system) {
                    Ok(s) => CellValue::Number(s as f64),
                    Err(e) => CellValue::Error(e),
                }
            }
            "YEAR" | "MONTH" | "DAY" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                let serial = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n.floor() as i64,
                    Err(e) => return CellValue::Error(e),
                };
                match serial_to_ymd(serial, self.date_system) {
                    Ok((y, m, d)) => CellValue::Number(match name {
                        "YEAR" => f64::from(y),
                        "MONTH" => f64::from(m),
                        _ => f64::from(d),
                    }),
                    Err(e) => CellValue::Error(e),
                }
            }
            "TODAY" => {
                if !args.is_empty() {
                    return CellValue::Error(CalcError::Value);
                }
                let default_serial = match self.date_system {
                    DateSystem::Date1900 => 46371,
                    DateSystem::Date1904 => 44909,
                };
                CellValue::Number(self.fixed_clock_serial.unwrap_or(default_serial) as f64)
            }
            "ISBLANK" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                let v = self.eval_expr(current_sheet, &args[0]);
                CellValue::Bool(matches!(v, CellValue::Empty))
            }
            "ISERROR" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                let v = self.eval_expr(current_sheet, &args[0]);
                CellValue::Bool(matches!(v, CellValue::Error(_)))
            }
            "IF" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let cond = match self.eval_expr(current_sheet, &args[0]).to_bool() {
                    Ok(b) => b,
                    Err(e) => return CellValue::Error(e),
                };
                if cond {
                    self.eval_expr(current_sheet, &args[1])
                } else if args.len() == 3 {
                    self.eval_expr(current_sheet, &args[2])
                } else {
                    CellValue::Bool(false)
                }
            }
            "IFERROR" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let v = self.eval_expr(current_sheet, &args[0]);
                if matches!(v, CellValue::Error(_)) {
                    self.eval_expr(current_sheet, &args[1])
                } else {
                    v
                }
            }
            "AND" => {
                if args.is_empty() {
                    return CellValue::Error(CalcError::Value);
                }
                let mut seen = false;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Empty => {}
                            CellValue::Error(e) => return CellValue::Error(e),
                            other => {
                                seen = true;
                                match other.to_bool() {
                                    Ok(false) => return CellValue::Bool(false),
                                    Ok(true) => {}
                                    Err(e) => return CellValue::Error(e),
                                }
                            }
                        }
                    }
                }
                if !seen {
                    CellValue::Error(CalcError::Value)
                } else {
                    CellValue::Bool(true)
                }
            }
            "OR" => {
                if args.is_empty() {
                    return CellValue::Error(CalcError::Value);
                }
                let mut seen = false;
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Empty => {}
                            CellValue::Error(e) => return CellValue::Error(e),
                            other => {
                                seen = true;
                                match other.to_bool() {
                                    Ok(true) => return CellValue::Bool(true),
                                    Ok(false) => {}
                                    Err(e) => return CellValue::Error(e),
                                }
                            }
                        }
                    }
                }
                if !seen {
                    CellValue::Error(CalcError::Value)
                } else {
                    CellValue::Bool(false)
                }
            }
            "NOT" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                match self.eval_expr(current_sheet, &args[0]).to_bool() {
                    Ok(b) => CellValue::Bool(!b),
                    Err(e) => CellValue::Error(e),
                }
            }
            "IFS" => {
                if args.len() < 2 || !args.len().is_multiple_of(2) {
                    return CellValue::Error(CalcError::Value);
                }
                for pair in args.as_chunks::<2>().0 {
                    match self.eval_expr(current_sheet, &pair[0]).to_bool() {
                        Ok(true) => return self.eval_expr(current_sheet, &pair[1]),
                        Ok(false) => {}
                        Err(e) => return CellValue::Error(e),
                    }
                }
                CellValue::Error(CalcError::Na)
            }
            "IFNA" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let v = self.eval_expr(current_sheet, &args[0]);
                if matches!(v, CellValue::Error(CalcError::Na)) {
                    self.eval_expr(current_sheet, &args[1])
                } else {
                    v
                }
            }
            "SUMIF" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let crit_arr = match self.eval_to_array(current_sheet, &args[0]) {
                    Ok(a) => a,
                    Err(e) => return CellValue::Error(e),
                };
                let crit_val = self.eval_expr(current_sheet, &args[1]);
                let sum_arr = if args.len() == 3 {
                    match self.eval_to_array(current_sheet, &args[2]) {
                        Ok(a) => a,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    crit_arr.clone()
                };
                if crit_arr.data.len() != sum_arr.data.len() {
                    return CellValue::Error(CalcError::Value);
                }
                let mut sum = 0.0;
                for (cv, sv) in crit_arr.data.iter().zip(sum_arr.data.iter()) {
                    if matches_criteria(cv, &crit_val)
                        && let CellValue::Number(n) = sv
                    {
                        sum += *n;
                    }
                }
                CellValue::Number(sum)
            }
            "COUNTIF" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let crit_arr = match self.eval_to_array(current_sheet, &args[0]) {
                    Ok(a) => a,
                    Err(e) => return CellValue::Error(e),
                };
                let crit_val = self.eval_expr(current_sheet, &args[1]);
                let cnt = crit_arr
                    .data
                    .iter()
                    .filter(|cv| matches_criteria(cv, &crit_val))
                    .count();
                CellValue::Number(cnt as f64)
            }
            "AVERAGEIF" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let crit_arr = match self.eval_to_array(current_sheet, &args[0]) {
                    Ok(a) => a,
                    Err(e) => return CellValue::Error(e),
                };
                let crit_val = self.eval_expr(current_sheet, &args[1]);
                let avg_arr = if args.len() == 3 {
                    match self.eval_to_array(current_sheet, &args[2]) {
                        Ok(a) => a,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    crit_arr.clone()
                };
                if crit_arr.data.len() != avg_arr.data.len() {
                    return CellValue::Error(CalcError::Value);
                }
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for (cv, av) in crit_arr.data.iter().zip(avg_arr.data.iter()) {
                    if matches_criteria(cv, &crit_val)
                        && let CellValue::Number(n) = av
                    {
                        sum += *n;
                        cnt += 1;
                    }
                }
                if cnt == 0 {
                    CellValue::Error(CalcError::Div0)
                } else {
                    CellValue::Number(sum / cnt as f64)
                }
            }
            "SUMIFS" => {
                if args.len() < 3 || args.len().is_multiple_of(2) {
                    return CellValue::Error(CalcError::Value);
                }
                let sum_arr = match self.eval_to_array(current_sheet, &args[0]) {
                    Ok(a) => a,
                    Err(e) => return CellValue::Error(e),
                };
                let mut pairs: Vec<(ArrayVal, CellValue)> = Vec::new();
                for ch in args[1..].as_chunks::<2>().0 {
                    let arr = match self.eval_to_array(current_sheet, &ch[0]) {
                        Ok(a) => a,
                        Err(e) => return CellValue::Error(e),
                    };
                    if arr.rows != sum_arr.rows || arr.cols != sum_arr.cols {
                        return CellValue::Error(CalcError::Value);
                    }
                    let crit = self.eval_expr(current_sheet, &ch[1]);
                    pairs.push((arr, crit));
                }
                let mut sum = 0.0;
                for i in 0..sum_arr.data.len() {
                    if pairs.iter().all(|(a, c)| matches_criteria(&a.data[i], c)) {
                        match &sum_arr.data[i] {
                            CellValue::Number(n) => sum += *n,
                            CellValue::Error(e) => return CellValue::Error(*e),
                            _ => {}
                        }
                    }
                }
                CellValue::Number(sum)
            }
            "COUNTIFS" => {
                if args.len() < 2 || !args.len().is_multiple_of(2) {
                    return CellValue::Error(CalcError::Value);
                }
                let mut pairs: Vec<(ArrayVal, CellValue)> = Vec::new();
                let mut expected_shape: Option<(usize, usize)> = None;
                for ch in args.as_chunks::<2>().0 {
                    let arr = match self.eval_to_array(current_sheet, &ch[0]) {
                        Ok(a) => a,
                        Err(e) => return CellValue::Error(e),
                    };
                    if let Some((er, ec)) = expected_shape {
                        if arr.rows != er || arr.cols != ec {
                            return CellValue::Error(CalcError::Value);
                        }
                    } else {
                        expected_shape = Some((arr.rows, arr.cols));
                    }
                    let crit = self.eval_expr(current_sheet, &ch[1]);
                    pairs.push((arr, crit));
                }
                let len = pairs[0].0.data.len();
                let mut cnt = 0usize;
                for i in 0..len {
                    if pairs.iter().all(|(a, c)| matches_criteria(&a.data[i], c)) {
                        cnt += 1;
                    }
                }
                CellValue::Number(cnt as f64)
            }
            "AVERAGEIFS" => {
                if args.len() < 3 || args.len().is_multiple_of(2) {
                    return CellValue::Error(CalcError::Value);
                }
                let avg_arr = match self.eval_to_array(current_sheet, &args[0]) {
                    Ok(a) => a,
                    Err(e) => return CellValue::Error(e),
                };
                let mut pairs: Vec<(ArrayVal, CellValue)> = Vec::new();
                for ch in args[1..].as_chunks::<2>().0 {
                    let arr = match self.eval_to_array(current_sheet, &ch[0]) {
                        Ok(a) => a,
                        Err(e) => return CellValue::Error(e),
                    };
                    if arr.rows != avg_arr.rows || arr.cols != avg_arr.cols {
                        return CellValue::Error(CalcError::Value);
                    }
                    let crit = self.eval_expr(current_sheet, &ch[1]);
                    pairs.push((arr, crit));
                }
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for i in 0..avg_arr.data.len() {
                    if pairs.iter().all(|(a, c)| matches_criteria(&a.data[i], c)) {
                        match &avg_arr.data[i] {
                            CellValue::Number(n) => {
                                sum += *n;
                                cnt += 1;
                            }
                            CellValue::Error(e) => return CellValue::Error(*e),
                            _ => {}
                        }
                    }
                }
                if cnt == 0 {
                    CellValue::Error(CalcError::Div0)
                } else {
                    CellValue::Number(sum / cnt as f64)
                }
            }
            "SUMPRODUCT" => {
                if args.is_empty() {
                    return CellValue::Error(CalcError::Value);
                }
                let mut arrays: Vec<ArrayVal> = Vec::with_capacity(args.len());
                for arg in args {
                    match self.eval_to_array(current_sheet, arg) {
                        Ok(a) => arrays.push(a),
                        Err(e) => return CellValue::Error(e),
                    }
                }
                let (rows, cols) = (arrays[0].rows, arrays[0].cols);
                if arrays.iter().any(|a| a.rows != rows || a.cols != cols) {
                    return CellValue::Error(CalcError::Value);
                }
                let mut total = 0.0;
                for i in 0..arrays[0].data.len() {
                    let mut prod = 1.0;
                    for a in &arrays {
                        match &a.data[i] {
                            CellValue::Error(e) => return CellValue::Error(*e),
                            CellValue::Number(n) => prod *= *n,
                            CellValue::Empty | CellValue::String(_) | CellValue::Bool(_) => {
                                prod = 0.0;
                            }
                        }
                    }
                    total += prod;
                }
                CellValue::Number(total)
            }
            "SUBTOTAL" => {
                if args.len() < 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let func_num = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                let (ignore_hidden, base_fn) = if (101..=111).contains(&func_num) {
                    (true, func_num - 100)
                } else if (1..=11).contains(&func_num) {
                    (false, func_num)
                } else {
                    return CellValue::Error(CalcError::Value);
                };
                let mut vals: Vec<CellValue> = Vec::new();
                for arg in &args[1..] {
                    self.collect_subtotal_values(current_sheet, arg, ignore_hidden, &mut vals);
                }
                for v in &vals {
                    if let CellValue::Error(e) = v {
                        return CellValue::Error(*e);
                    }
                }
                match base_fn {
                    1 => {
                        let nums: Vec<f64> = vals
                            .iter()
                            .filter_map(|v| match v {
                                CellValue::Number(n) => Some(*n),
                                _ => None,
                            })
                            .collect();
                        if nums.is_empty() {
                            CellValue::Error(CalcError::Div0)
                        } else {
                            CellValue::Number(nums.iter().sum::<f64>() / nums.len() as f64)
                        }
                    }
                    2 => {
                        let c = vals
                            .iter()
                            .filter(|v| matches!(v, CellValue::Number(_)))
                            .count();
                        CellValue::Number(c as f64)
                    }
                    3 => {
                        let c = vals
                            .iter()
                            .filter(|v| !matches!(v, CellValue::Empty))
                            .count();
                        CellValue::Number(c as f64)
                    }
                    4 => {
                        let m = vals
                            .iter()
                            .filter_map(|v| match v {
                                CellValue::Number(n) => Some(*n),
                                _ => None,
                            })
                            .fold(None, |acc: Option<f64>, n| {
                                Some(acc.map_or(n, |a| a.max(n)))
                            })
                            .unwrap_or(0.0);
                        CellValue::Number(m)
                    }
                    5 => {
                        let m = vals
                            .iter()
                            .filter_map(|v| match v {
                                CellValue::Number(n) => Some(*n),
                                _ => None,
                            })
                            .fold(None, |acc: Option<f64>, n| {
                                Some(acc.map_or(n, |a| a.min(n)))
                            })
                            .unwrap_or(0.0);
                        CellValue::Number(m)
                    }
                    6 => {
                        let nums: Vec<f64> = vals
                            .iter()
                            .filter_map(|v| match v {
                                CellValue::Number(n) => Some(*n),
                                _ => None,
                            })
                            .collect();
                        if nums.is_empty() {
                            CellValue::Number(0.0)
                        } else {
                            CellValue::Number(nums.iter().product())
                        }
                    }
                    9 => {
                        let s: f64 = vals
                            .iter()
                            .filter_map(|v| match v {
                                CellValue::Number(n) => Some(*n),
                                _ => None,
                            })
                            .sum();
                        CellValue::Number(s)
                    }
                    _ => CellValue::Error(CalcError::Value),
                }
            }
            "XLOOKUP" => match self.fn_xlookup(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            "VLOOKUP" => self.fn_vlookup(current_sheet, args),
            "MATCH" => self.fn_match(current_sheet, args),
            "INDEX" => match self.fn_index(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            "FILTER" => match self.fn_filter(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            "SORT" => match self.fn_sort(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            "UNIQUE" => match self.fn_unique(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            "SEQUENCE" => match self.fn_sequence(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            "TEXT" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let val = self.eval_expr(current_sheet, &args[0]);
                if let CellValue::Error(e) = val {
                    return CellValue::Error(e);
                }
                let fmt = match self.eval_expr(current_sheet, &args[1]).to_text() {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                match format_excel_text(&val, &fmt, self.date_system) {
                    Ok(s) => CellValue::String(s),
                    Err(e) => CellValue::Error(e),
                }
            }
            "TEXTJOIN" => {
                if args.len() < 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let delim = match self.eval_expr(current_sheet, &args[0]).to_text() {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let ignore_empty = match self.eval_expr(current_sheet, &args[1]).to_bool() {
                    Ok(b) => b,
                    Err(e) => return CellValue::Error(e),
                };
                let mut parts: Vec<String> = Vec::new();
                for arg in &args[2..] {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Error(e) => return CellValue::Error(e),
                            CellValue::Empty => {
                                if !ignore_empty {
                                    parts.push(String::new());
                                }
                            }
                            other => {
                                let t = match other.to_text() {
                                    Ok(s) => s,
                                    Err(e) => return CellValue::Error(e),
                                };
                                if !(ignore_empty && t.is_empty()) {
                                    parts.push(t);
                                }
                            }
                        }
                    }
                }
                CellValue::String(parts.join(&delim))
            }
            "CONCAT" | "CONCATENATE" => {
                let mut out = String::new();
                for arg in args {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v.to_text() {
                            Ok(s) => out.push_str(&s),
                            Err(e) => return CellValue::Error(e),
                        }
                    }
                }
                CellValue::String(out)
            }
            "LEN" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                match self.eval_expr(current_sheet, &args[0]).to_text() {
                    Ok(s) => CellValue::Number(s.chars().count() as f64),
                    Err(e) => CellValue::Error(e),
                }
            }
            "LEFT" | "RIGHT" => {
                if args.is_empty() || args.len() > 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let s = match self.eval_expr(current_sheet, &args[0]).to_text() {
                    Ok(t) => t,
                    Err(e) => return CellValue::Error(e),
                };
                let n = if args.len() == 2 {
                    match self.eval_expr(current_sheet, &args[1]).to_number() {
                        Ok(v) if v >= 0.0 => v.trunc() as usize,
                        Ok(_) => return CellValue::Error(CalcError::Value),
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    1
                };
                let chars: Vec<char> = s.chars().collect();
                let res: String = if name == "LEFT" {
                    chars.into_iter().take(n).collect()
                } else {
                    let skip = chars.len().saturating_sub(n);
                    chars.into_iter().skip(skip).collect()
                };
                CellValue::String(res)
            }
            "MID" => {
                if args.len() != 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let s = match self.eval_expr(current_sheet, &args[0]).to_text() {
                    Ok(t) => t,
                    Err(e) => return CellValue::Error(e),
                };
                let start = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(v) if v >= 1.0 => (v.trunc() as usize) - 1,
                    Ok(_) => return CellValue::Error(CalcError::Value),
                    Err(e) => return CellValue::Error(e),
                };
                let len = match self.eval_expr(current_sheet, &args[2]).to_number() {
                    Ok(v) if v >= 0.0 => v.trunc() as usize,
                    Ok(_) => return CellValue::Error(CalcError::Value),
                    Err(e) => return CellValue::Error(e),
                };
                CellValue::String(s.chars().skip(start).take(len).collect())
            }
            "TRIM" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                match self.eval_expr(current_sheet, &args[0]).to_text() {
                    Ok(s) => CellValue::String(s.split_whitespace().collect::<Vec<_>>().join(" ")),
                    Err(e) => CellValue::Error(e),
                }
            }
            "UPPER" | "LOWER" => {
                if args.len() != 1 {
                    return CellValue::Error(CalcError::Value);
                }
                match self.eval_expr(current_sheet, &args[0]).to_text() {
                    Ok(s) => CellValue::String(if name == "UPPER" {
                        s.to_uppercase()
                    } else {
                        s.to_lowercase()
                    }),
                    Err(e) => CellValue::Error(e),
                }
            }
            "DAYS" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let end_s = match self.eval_date_serial(current_sheet, &args[0]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let start_s = match self.eval_date_serial(current_sheet, &args[1]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                CellValue::Number((end_s - start_s) as f64)
            }
            "DATEDIF" => {
                if args.len() != 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let start_s = match self.eval_date_serial(current_sheet, &args[0]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let end_s = match self.eval_date_serial(current_sheet, &args[1]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let unit = match self.eval_expr(current_sheet, &args[2]).to_text() {
                    Ok(s) => s.trim().to_ascii_uppercase(),
                    Err(e) => return CellValue::Error(e),
                };
                if start_s > end_s {
                    return CellValue::Error(CalcError::Num);
                }
                let (y1, m1, d1) = match serial_to_ymd(start_s, self.date_system) {
                    Ok(t) => t,
                    Err(e) => return CellValue::Error(e),
                };
                let (y2, m2, d2) = match serial_to_ymd(end_s, self.date_system) {
                    Ok(t) => t,
                    Err(e) => return CellValue::Error(e),
                };
                let res = match unit.as_str() {
                    "D" => end_s - start_s,
                    "Y" => {
                        let mut years = i64::from(y2 - y1);
                        if (m2, d2) < (m1, d1) {
                            years -= 1;
                        }
                        years.max(0)
                    }
                    "M" => {
                        let mut months = i64::from(y2 - y1) * 12 + (i64::from(m2) - i64::from(m1));
                        if d2 < d1 {
                            months -= 1;
                        }
                        months.max(0)
                    }
                    "YM" => {
                        let mut months = i64::from(m2) - i64::from(m1);
                        if d2 < d1 {
                            months -= 1;
                        }
                        months.rem_euclid(12)
                    }
                    "MD" => {
                        if d2 >= d1 {
                            i64::from(d2 - d1)
                        } else {
                            let prev_m = if m2 == 1 { 12 } else { m2 - 1 };
                            let prev_y = if m2 == 1 { y2 - 1 } else { y2 };
                            let prev_days = days_in_month(prev_y, prev_m);
                            i64::from(prev_days.saturating_sub(d1) + d2)
                        }
                    }
                    "YD" => {
                        let adj_y = if (m2, d2) >= (m1, d1) { y2 } else { y2 - 1 };
                        let clamped_d = d1.min(days_in_month(adj_y, m1));
                        match ymd_to_serial(adj_y, m1 as i32, clamped_d as i32, self.date_system) {
                            Ok(s) => end_s - s,
                            Err(e) => return CellValue::Error(e),
                        }
                    }
                    _ => return CellValue::Error(CalcError::Num),
                };
                CellValue::Number(res as f64)
            }
            "EOMONTH" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let start_s = match self.eval_date_serial(current_sheet, &args[0]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let months = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                let (y, m, _) = match serial_to_ymd(start_s, self.date_system) {
                    Ok(t) => t,
                    Err(e) => return CellValue::Error(e),
                };
                let total_m = (y - 1) * 12 + (m as i32 - 1) + months;
                let ty = total_m.div_euclid(12) + 1;
                let tm = (total_m.rem_euclid(12) + 1) as u32;
                let last_d = days_in_month(ty, tm);
                match ymd_to_serial(ty, tm as i32, last_d as i32, self.date_system) {
                    Ok(s) => CellValue::Number(s as f64),
                    Err(e) => CellValue::Error(e),
                }
            }
            "WORKDAY" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let start_s = match self.eval_date_serial(current_sheet, &args[0]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let days = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(n) => n.trunc() as i64,
                    Err(e) => return CellValue::Error(e),
                };
                let holidays = if args.len() == 3 {
                    match self.collect_holiday_serials(current_sheet, &args[2]) {
                        Ok(h) => h,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    HashSet::new()
                };
                let mut cur = start_s;
                let step = if days >= 0 { 1 } else { -1 };
                let mut rem = days.abs();
                while rem > 0 {
                    cur += step;
                    if cur < 0 {
                        return CellValue::Error(CalcError::Num);
                    }
                    let wd = match serial_weekday_iso(cur, self.date_system) {
                        Ok(w) => w,
                        Err(e) => return CellValue::Error(e),
                    };
                    if wd < 5 && !holidays.contains(&cur) {
                        rem -= 1;
                    }
                }
                CellValue::Number(cur as f64)
            }
            "NETWORKDAYS" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CalcError::Value);
                }
                let start_s = match self.eval_date_serial(current_sheet, &args[0]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let end_s = match self.eval_date_serial(current_sheet, &args[1]) {
                    Ok(s) => s,
                    Err(e) => return CellValue::Error(e),
                };
                let holidays = if args.len() == 3 {
                    match self.collect_holiday_serials(current_sheet, &args[2]) {
                        Ok(h) => h,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    HashSet::new()
                };
                let (lo, hi, sign) = if start_s <= end_s {
                    (start_s, end_s, 1i64)
                } else {
                    (end_s, start_s, -1i64)
                };
                let mut count = 0i64;
                for s in lo..=hi {
                    let wd = match serial_weekday_iso(s, self.date_system) {
                        Ok(w) => w,
                        Err(e) => return CellValue::Error(e),
                    };
                    if wd < 5 && !holidays.contains(&s) {
                        count += 1;
                    }
                }
                CellValue::Number((count * sign) as f64)
            }
            "ROUNDUP" | "ROUNDDOWN" => {
                if args.len() != 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let val = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n,
                    Err(e) => return CellValue::Error(e),
                };
                let digits = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(n) => n.trunc() as i32,
                    Err(e) => return CellValue::Error(e),
                };
                let factor = 10f64.powi(digits);
                if !factor.is_finite() || factor == 0.0 {
                    return CellValue::Number(val);
                }
                let scaled = val * factor;
                let res = if name == "ROUNDUP" {
                    if scaled >= 0.0 {
                        scaled.ceil()
                    } else {
                        scaled.floor()
                    }
                } else {
                    scaled.trunc()
                };
                CellValue::Number(res / factor)
            }
            "PMT" => {
                if args.len() < 3 || args.len() > 5 {
                    return CellValue::Error(CalcError::Value);
                }
                let rate = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n,
                    Err(e) => return CellValue::Error(e),
                };
                let nper = match self.eval_expr(current_sheet, &args[1]).to_number() {
                    Ok(n) => n,
                    Err(e) => return CellValue::Error(e),
                };
                let pv = match self.eval_expr(current_sheet, &args[2]).to_number() {
                    Ok(n) => n,
                    Err(e) => return CellValue::Error(e),
                };
                let fv = if args.len() >= 4 {
                    match self.eval_expr(current_sheet, &args[3]).to_number() {
                        Ok(n) => n,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    0.0
                };
                let pay_type = if args.len() == 5 {
                    match self.eval_expr(current_sheet, &args[4]).to_number() {
                        Ok(n) => {
                            if n != 0.0 {
                                1.0
                            } else {
                                0.0
                            }
                        }
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    0.0
                };
                if nper == 0.0 {
                    return CellValue::Error(CalcError::Num);
                }
                let pmt = if rate.abs() < 1e-15 {
                    -(pv + fv) / nper
                } else {
                    let pvif = (1.0 + rate).powf(nper);
                    -rate * (pv * pvif + fv) / ((1.0 + rate * pay_type) * (pvif - 1.0))
                };
                if pmt.is_finite() {
                    CellValue::Number(pmt)
                } else {
                    CellValue::Error(CalcError::Num)
                }
            }
            "NPV" => {
                if args.len() < 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let rate = match self.eval_expr(current_sheet, &args[0]).to_number() {
                    Ok(n) => n,
                    Err(e) => return CellValue::Error(e),
                };
                if (1.0 + rate).abs() < 1e-15 {
                    return CellValue::Error(CalcError::Div0);
                }
                let mut npv = 0.0;
                let mut period = 0i32;
                for arg in &args[1..] {
                    for v in self.collect_arg_values(current_sheet, arg) {
                        match v {
                            CellValue::Error(e) => return CellValue::Error(e),
                            CellValue::Number(cf) => {
                                period += 1;
                                npv += cf / (1.0 + rate).powi(period);
                            }
                            _ => {}
                        }
                    }
                }
                if npv.is_finite() {
                    CellValue::Number(npv)
                } else {
                    CellValue::Error(CalcError::Num)
                }
            }
            "IRR" => {
                if args.is_empty() || args.len() > 2 {
                    return CellValue::Error(CalcError::Value);
                }
                let mut cfs: Vec<f64> = Vec::new();
                for v in self.collect_arg_values(current_sheet, &args[0]) {
                    match v {
                        CellValue::Error(e) => return CellValue::Error(e),
                        CellValue::Number(n) => cfs.push(n),
                        _ => {}
                    }
                }
                let guess = if args.len() == 2 {
                    match self.eval_expr(current_sheet, &args[1]).to_number() {
                        Ok(n) => n,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    0.1
                };
                match compute_irr(&cfs, guess) {
                    Ok(r) => CellValue::Number(r),
                    Err(e) => CellValue::Error(e),
                }
            }
            "LET" => match self.fn_let(current_sheet, args) {
                Ok(a) => a.data.into_iter().next().unwrap_or(CellValue::Empty),
                Err(e) => CellValue::Error(e),
            },
            _ => CellValue::Error(CalcError::Name),
        }
    }
}

#[derive(Debug, Clone)]
struct ArrayVal {
    rows: usize,
    cols: usize,
    data: Vec<CellValue>,
}

fn eval_binary_scalar(op: BinOp, lv: &CellValue, rv: &CellValue) -> CellValue {
    if let CellValue::Error(e) = lv {
        return CellValue::Error(*e);
    }
    if let CellValue::Error(e) = rv {
        return CellValue::Error(*e);
    }
    match op {
        BinOp::Concat => match (lv.to_text(), rv.to_text()) {
            (Ok(a), Ok(b)) => CellValue::String(format!("{a}{b}")),
            (Err(e), _) | (_, Err(e)) => CellValue::Error(e),
        },
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => {
            let (a, b) = match (lv.to_number(), rv.to_number()) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => return CellValue::Error(e),
            };
            let res = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => {
                    if b == 0.0 {
                        return CellValue::Error(CalcError::Div0);
                    }
                    a / b
                }
                BinOp::Pow => a.powf(b),
                _ => unreachable!(),
            };
            if !res.is_finite() {
                CellValue::Error(CalcError::Num)
            } else {
                CellValue::Number(res)
            }
        }
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let cmp = compare_cell_values(lv, rv);
            let matched = match op {
                BinOp::Eq => cmp == 0,
                BinOp::Ne => cmp != 0,
                BinOp::Lt => cmp < 0,
                BinOp::Le => cmp <= 0,
                BinOp::Gt => cmp > 0,
                BinOp::Ge => cmp >= 0,
                _ => unreachable!(),
            };
            CellValue::Bool(matched)
        }
    }
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn matches_criteria(val: &CellValue, crit: &CellValue) -> bool {
    if matches!(val, CellValue::Error(_)) {
        return val == crit;
    }
    match crit {
        CellValue::Empty => matches!(val, CellValue::Empty),
        CellValue::Bool(b) => matches!(val, CellValue::Bool(vb) if vb == b),
        CellValue::Number(n) => match val {
            CellValue::Number(vn) => (vn - n).abs() <= 1e-12,
            _ => false,
        },
        CellValue::Error(_) => val == crit,
        CellValue::String(s) => {
            if let Some(rest) = s.strip_prefix(">=") {
                if let Ok(rhs) = rest.trim().parse::<f64>() {
                    return matches!(val, CellValue::Number(vn) if *vn >= rhs - 1e-12);
                }
                return compare_cell_values(val, &CellValue::String(rest.to_owned())) >= 0;
            }
            if let Some(rest) = s.strip_prefix("<=") {
                if let Ok(rhs) = rest.trim().parse::<f64>() {
                    return matches!(val, CellValue::Number(vn) if *vn <= rhs + 1e-12);
                }
                return compare_cell_values(val, &CellValue::String(rest.to_owned())) <= 0;
            }
            if let Some(rest) = s.strip_prefix("<>") {
                if rest.is_empty() {
                    return !matches!(val, CellValue::Empty);
                }
                let inner = parse_literal_raw(rest);
                return !matches_criteria(val, &inner);
            }
            if let Some(rest) = s.strip_prefix('>') {
                if let Ok(rhs) = rest.trim().parse::<f64>() {
                    return matches!(val, CellValue::Number(vn) if *vn > rhs + 1e-12);
                }
                return compare_cell_values(val, &CellValue::String(rest.to_owned())) > 0;
            }
            if let Some(rest) = s.strip_prefix('<') {
                if let Ok(rhs) = rest.trim().parse::<f64>() {
                    return matches!(val, CellValue::Number(vn) if *vn < rhs - 1e-12);
                }
                return compare_cell_values(val, &CellValue::String(rest.to_owned())) < 0;
            }
            let target = s.strip_prefix('=').unwrap_or(s);
            if target.is_empty() {
                return matches!(val, CellValue::Empty);
            }
            if let Ok(rhs) = target.trim().parse::<f64>()
                && let CellValue::Number(vn) = val
            {
                return (vn - rhs).abs() <= 1e-12;
            }
            match val {
                CellValue::String(vs) => {
                    if target.contains('*') || target.contains('?') {
                        wildcard_match(target, vs)
                    } else {
                        vs.eq_ignore_ascii_case(target)
                    }
                }
                CellValue::Bool(vb) => {
                    (target.eq_ignore_ascii_case("TRUE") && *vb)
                        || (target.eq_ignore_ascii_case("FALSE") && !*vb)
                }
                _ => false,
            }
        }
    }
}

fn compute_irr(cfs: &[f64], guess: f64) -> Result<f64, CalcError> {
    if cfs.len() < 2 {
        return Err(CalcError::Num);
    }
    let has_pos = cfs.iter().any(|&v| v > 0.0);
    let has_neg = cfs.iter().any(|&v| v < 0.0);
    if !has_pos || !has_neg {
        return Err(CalcError::Num);
    }
    let eval_f = |r: f64| -> (f64, f64) {
        let mut f = 0.0;
        let mut df = 0.0;
        for (i, &cf) in cfs.iter().enumerate() {
            let p = i as i32;
            let denom = (1.0 + r).powi(p);
            f += cf / denom;
            if i > 0 {
                df -= (i as f64) * cf / (denom * (1.0 + r));
            }
        }
        (f, df)
    };
    let mut r = guess;
    for _ in 0..100 {
        if r <= -1.0 || !r.is_finite() {
            break;
        }
        let (f, df) = eval_f(r);
        if f.abs() < 1e-11 {
            return Ok(r);
        }
        if df.abs() < 1e-18 {
            break;
        }
        let next = r - f / df;
        if (next - r).abs() < 1e-11 && eval_f(next).0.abs() < 1e-8 {
            return Ok(next);
        }
        r = next;
    }
    // Bisection fallback on [-0.9999, 10.0]
    let grid: [f64; 10] = [-0.999, -0.5, -0.1, 0.0, 0.1, 0.25, 0.5, 1.0, 3.0, 10.0];
    for w in grid.windows(2) {
        let (mut lo, mut hi) = (w[0], w[1]);
        let (mut flo, _) = eval_f(lo);
        let (fhi, _) = eval_f(hi);
        if flo.is_finite() && fhi.is_finite() && flo * fhi <= 0.0 {
            for _ in 0..100 {
                let mid = 0.5 * (lo + hi);
                let (fmid, _) = eval_f(mid);
                if fmid.abs() < 1e-11 || (hi - lo).abs() < 1e-12 {
                    return Ok(mid);
                }
                if flo * fmid <= 0.0 {
                    hi = mid;
                } else {
                    lo = mid;
                    flo = fmid;
                }
            }
        }
    }
    Err(CalcError::Num)
}

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn parse_iso_date_to_serial(s: &str, system: DateSystem) -> Result<i64, CalcError> {
    let t = s.trim();
    let sep = if t.contains('-') {
        '-'
    } else if t.contains('/') {
        '/'
    } else {
        return Err(CalcError::Value);
    };
    let parts: Vec<&str> = t.split(sep).collect();
    if parts.len() != 3 {
        return Err(CalcError::Value);
    }
    let y: i32 = parts[0].parse().map_err(|_| CalcError::Value)?;
    let m: i32 = parts[1].parse().map_err(|_| CalcError::Value)?;
    let d: i32 = parts[2].parse().map_err(|_| CalcError::Value)?;
    ymd_to_serial(y, m, d, system)
}

/// Returns ISO weekday 0=Mon .. 4=Fri, 5=Sat, 6=Sun.
fn serial_weekday_iso(serial: i64, system: DateSystem) -> Result<u32, CalcError> {
    let (y, m, d) = serial_to_ymd(serial, system)?;
    let epoch_days = days_from_civil(y, m, d);
    // 1970-01-01 was Thursday (3)
    Ok((epoch_days + 3).rem_euclid(7) as u32)
}

fn format_with_commas(int_str: &str) -> String {
    let bytes = int_str.as_bytes();
    let mut out = String::with_capacity(int_str.len() + int_str.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn format_excel_text(val: &CellValue, fmt: &str, system: DateSystem) -> Result<String, CalcError> {
    let n = match val {
        CellValue::String(s) => return Ok(s.clone()),
        CellValue::Empty => 0.0,
        _ => val.to_number()?,
    };
    let lower = fmt.to_ascii_lowercase();
    if lower.contains("yyyy") || lower.contains("yy") {
        let serial = n.floor() as i64;
        let (y, m, d) = serial_to_ymd(serial, system)?;
        let mut out = lower;
        out = out.replace("yyyy", &format!("{y:04}"));
        out = out.replace("yy", &format!("{:02}", y.rem_euclid(100)));
        out = out.replace("mm", &format!("{m:02}"));
        out = out.replace("dd", &format!("{d:02}"));
        return Ok(out);
    }

    let is_percent = fmt.contains('%');
    let scaled = if is_percent { n * 100.0 } else { n };
    let negative = scaled < 0.0;
    let abs = scaled.abs();

    let mut prefix = String::new();
    for ch in fmt.chars() {
        if matches!(ch, '$' | '¥' | '€' | '£') {
            prefix.push(ch);
        }
    }
    let has_comma = fmt.contains(',');
    let decimals = if let Some(dot_idx) = fmt.find('.') {
        fmt[dot_idx + 1..]
            .chars()
            .take_while(|c| *c == '0' || *c == '#')
            .count()
    } else {
        0
    };
    let rounded = excel_round(abs, decimals as i32);
    let formatted = format!("{rounded:.prec$}", prec = decimals);
    let (int_part, frac_part) = match formatted.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (formatted.as_str(), None),
    };
    let int_out = if has_comma {
        format_with_commas(int_part)
    } else {
        int_part.to_owned()
    };
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&prefix);
    out.push_str(&int_out);
    if let Some(f) = frac_part {
        out.push('.');
        out.push_str(f);
    }
    if is_percent {
        out.push('%');
    }
    Ok(out)
}

fn format_excel_number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_owned();
    }
    if !n.is_finite() {
        return "#NUM!".to_owned();
    }
    // Round to 15 significant digits (Excel's IEEE-754 display precision)
    let abs = n.abs();
    if (1e-4..1e15).contains(&abs) {
        let log10 = abs.log10().floor() as i32;
        let dec = (14 - log10).clamp(0, 12);
        let factor = 10f64.powi(dec);
        let rounded = (n * factor).round() / factor;
        if rounded.fract() == 0.0 && rounded.abs() < 1e15 {
            return format!("{}", rounded as i64);
        }
        let s = format!("{rounded:.prec$}", prec = dec as usize);
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        return if trimmed == "-0" {
            "0".to_owned()
        } else {
            trimmed.to_owned()
        };
    }
    format!("{n}")
}

fn excel_round(val: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    if !factor.is_finite() || factor == 0.0 {
        return val;
    }
    // Excel rounds half away from zero (same as f64::round)
    let scaled = val * factor;
    // Mitigate binary float representation edge cases like 1234.565 * 100 = 123456.49999999999
    let eps = scaled.abs() * 1e-12;
    let adjusted = if scaled >= 0.0 {
        (scaled + eps).round()
    } else {
        (scaled - eps).round()
    };
    adjusted / factor
}

fn parse_literal_raw(raw: &str) -> CellValue {
    let t = raw.trim();
    if t.is_empty() {
        return CellValue::Empty;
    }
    if let Some(e) = CalcError::from_code(t) {
        return CellValue::Error(e);
    }
    if t.eq_ignore_ascii_case("TRUE") {
        return CellValue::Bool(true);
    }
    if t.eq_ignore_ascii_case("FALSE") {
        return CellValue::Bool(false);
    }
    if let Ok(n) = t.parse::<f64>()
        && n.is_finite()
    {
        return CellValue::Number(n);
    }
    CellValue::String(raw.to_owned())
}

fn compare_cell_values(a: &CellValue, b: &CellValue) -> i8 {
    match (a, b) {
        (CellValue::Empty, CellValue::Empty) => 0,
        (CellValue::Empty, CellValue::Number(n)) => 0.0f64.total_cmp(n) as i8,
        (CellValue::Number(n), CellValue::Empty) => n.total_cmp(&0.0) as i8,
        (CellValue::Empty, CellValue::String(s)) => "".cmp(s.as_str()) as i8,
        (CellValue::String(s), CellValue::Empty) => s.as_str().cmp("") as i8,
        (CellValue::Empty, CellValue::Bool(bv)) => false.cmp(bv) as i8,
        (CellValue::Bool(av), CellValue::Empty) => av.cmp(&false) as i8,
        (CellValue::Number(x), CellValue::Number(y)) => {
            if (x - y).abs() <= 1e-12 {
                0
            } else if x < y {
                -1
            } else {
                1
            }
        }
        (CellValue::String(x), CellValue::String(y)) => {
            x.to_lowercase().cmp(&y.to_lowercase()) as i8
        }
        (CellValue::Bool(x), CellValue::Bool(y)) => x.cmp(y) as i8,
        // Excel type ordering: Number < String < Bool
        (CellValue::Number(_), _) => -1,
        (_, CellValue::Number(_)) => 1,
        (CellValue::String(_), CellValue::Bool(_)) => -1,
        (CellValue::Bool(_), CellValue::String(_)) => 1,
        _ => 0,
    }
}

fn parse_formula_expr(body: &str) -> Result<Expr, CalcError> {
    let tokens = tokenize(body)?;
    let mut p = Parser { tokens, pos: 0 };
    let expr = p.parse_expr()?;
    if p.pos != p.tokens.len() {
        return Err(CalcError::Value);
    }
    Ok(expr)
}

// =========================================================================
// Formula Reference Relocation & Dependency Tracing (T086)
// =========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefShiftOp {
    InsertRows { at: u32, count: u32 },
    DeleteRows { at: u32, count: u32 },
    InsertCols { at: u32, count: u32 },
    DeleteCols { at: u32, count: u32 },
}

fn quote_sheet_prefix(sheet: &str) -> String {
    if sheet.chars().all(|c| c.is_alphanumeric() || c == '_') && !sheet.is_empty() {
        format!("{sheet}!")
    } else {
        format!("'{}'!", sheet.replace('\'', "''"))
    }
}

fn scan_string_literal(chars: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        if chars[i] == quote {
            if i + 1 < chars.len() && chars[i + 1] == quote {
                i += 2;
            } else {
                return i + 1;
            }
        } else {
            i += 1;
        }
    }
    chars.len()
}

fn scan_bracket_spec(chars: &[char], start: usize) -> usize {
    let mut i = start;
    let mut depth = 0usize;
    while i < chars.len() {
        if chars[i] == '[' {
            depth += 1;
        } else if chars[i] == ']' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    chars.len()
}

/// Shift relative cell references in `formula` by `(d_row, d_col)` for copy/paste or fill.
/// Absolute `$` components are preserved unchanged. Negative shifted coordinates become `#REF!`.
pub fn translate_formula_refs(formula: &str, d_row: i32, d_col: i32) -> String {
    if !formula.trim_start().starts_with('=') || (d_row == 0 && d_col == 0) {
        return formula.to_owned();
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::with_capacity(formula.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' || ch == '\'' {
            let end = scan_string_literal(&chars, i, ch);
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        if ch == '[' {
            let end = scan_bracket_spec(&chars, i);
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric()
                    || chars[i] == '_'
                    || chars[i] == '$'
                    || chars[i] == '.')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let next_ch = chars.get(i).copied();
            if !matches!(next_ch, Some('(' | '!' | '['))
                && let Some((r, c, abs_r, abs_c)) = parse_cell_address_flags(&word)
            {
                let nr = if abs_r {
                    r as i64
                } else {
                    r as i64 + i64::from(d_row)
                };
                let nc = if abs_c {
                    c as i64
                } else {
                    c as i64 + i64::from(d_col)
                };
                if nr < 0 || nc < 0 {
                    out.push_str("#REF!");
                } else {
                    out.push_str(&format_cell_address_flags(
                        nr as u32, nc as u32, abs_r, abs_c,
                    ));
                }
            } else {
                out.push_str(&word);
            }
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn apply_shift_single(row: u32, col: u32, op: RefShiftOp) -> Option<(u32, u32)> {
    match op {
        RefShiftOp::InsertRows { at, count } => {
            Some((if row >= at { row + count } else { row }, col))
        }
        RefShiftOp::DeleteRows { at, count } => {
            if row >= at && row < at + count {
                None
            } else if row >= at + count {
                Some((row - count, col))
            } else {
                Some((row, col))
            }
        }
        RefShiftOp::InsertCols { at, count } => {
            Some((row, if col >= at { col + count } else { col }))
        }
        RefShiftOp::DeleteCols { at, count } => {
            if col >= at && col < at + count {
                None
            } else if col >= at + count {
                Some((row, col - count))
            } else {
                Some((row, col))
            }
        }
    }
}

fn apply_shift_range(
    r1: u32,
    c1: u32,
    r2: u32,
    c2: u32,
    op: RefShiftOp,
) -> Option<(u32, u32, u32, u32)> {
    match op {
        RefShiftOp::InsertRows { at, count } => {
            let nr1 = if r1 >= at { r1 + count } else { r1 };
            let nr2 = if r2 >= at { r2 + count } else { r2 };
            Some((nr1, c1, nr2, c2))
        }
        RefShiftOp::DeleteRows { at, count } => {
            let end = at + count;
            if r1 >= at && r2 < end {
                return None;
            }
            let nr1 = if r1 >= end {
                r1 - count
            } else if r1 >= at {
                at
            } else {
                r1
            };
            let nr2 = if r2 >= end {
                r2 - count
            } else if r2 >= at {
                at.saturating_sub(1)
            } else {
                r2
            };
            if nr1 > nr2 {
                None
            } else {
                Some((nr1, c1, nr2, c2))
            }
        }
        RefShiftOp::InsertCols { at, count } => {
            let nc1 = if c1 >= at { c1 + count } else { c1 };
            let nc2 = if c2 >= at { c2 + count } else { c2 };
            Some((r1, nc1, r2, nc2))
        }
        RefShiftOp::DeleteCols { at, count } => {
            let end = at + count;
            if c1 >= at && c2 < end {
                return None;
            }
            let nc1 = if c1 >= end {
                c1 - count
            } else if c1 >= at {
                at
            } else {
                c1
            };
            let nc2 = if c2 >= end {
                c2 - count
            } else if c2 >= at {
                at.saturating_sub(1)
            } else {
                c2
            };
            if nc1 > nc2 {
                None
            } else {
                Some((r1, nc1, r2, nc2))
            }
        }
    }
}

/// Shift cell and range references in `formula` (living on `formula_sheet`) when rows/cols
/// are inserted or deleted on `edited_sheet`. Both relative and absolute `$` refs shift.
pub fn shift_formula_refs_for_edit(
    formula: &str,
    formula_sheet: &str,
    edited_sheet: &str,
    op: RefShiftOp,
) -> String {
    if !formula.trim_start().starts_with('=') {
        return formula.to_owned();
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::with_capacity(formula.len() + 16);
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            let end = scan_string_literal(&chars, i, '"');
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        if ch == '[' {
            let end = scan_bracket_spec(&chars, i);
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }

        // Check quoted sheet prefix: 'Sheet Name'!Ref[:Ref2]
        if ch == '\'' {
            let end = scan_string_literal(&chars, i, '\'');
            let raw_quoted: String = chars[i..end].iter().collect();
            let inner = raw_quoted
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .unwrap_or("")
                .replace("''", "'");
            if end < chars.len() && chars[end] == '!' {
                let target_matches = inner.eq_ignore_ascii_case(edited_sheet);
                let after_bang = end + 1;
                if let Some((consumed, rewritten)) =
                    try_rewrite_ref_at(&chars, after_bang, target_matches, op)
                {
                    if rewritten == "#REF!" {
                        out.push_str("#REF!");
                    } else {
                        out.push_str(&quote_sheet_prefix(&inner));
                        out.push_str(&rewritten);
                    }
                    i = after_bang + consumed;
                    continue;
                }
            }
            out.push_str(&raw_quoted);
            i = end;
            continue;
        }

        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            let mut j = i;
            while j < chars.len()
                && (chars[j].is_alphanumeric()
                    || chars[j] == '_'
                    || chars[j] == '$'
                    || chars[j] == '.')
            {
                j += 1;
            }
            let word: String = chars[start..j].iter().collect();
            // Unquoted sheet prefix: Sheet2!Ref[:Ref2]
            if j < chars.len() && chars[j] == '!' {
                let target_matches = word.eq_ignore_ascii_case(edited_sheet);
                let after_bang = j + 1;
                if let Some((consumed, rewritten)) =
                    try_rewrite_ref_at(&chars, after_bang, target_matches, op)
                {
                    if rewritten == "#REF!" {
                        out.push_str("#REF!");
                    } else {
                        out.push_str(&word);
                        out.push('!');
                        out.push_str(&rewritten);
                    }
                    i = after_bang + consumed;
                    continue;
                }
            }
            // Local reference (no sheet prefix)
            let next_ch = chars.get(j).copied();
            if !matches!(next_ch, Some('(' | '!' | '[')) {
                let target_matches = formula_sheet.eq_ignore_ascii_case(edited_sheet);
                if let Some((consumed, rewritten)) =
                    try_rewrite_ref_at(&chars, start, target_matches, op)
                {
                    out.push_str(&rewritten);
                    i = start + consumed;
                    continue;
                }
            }
            out.push_str(&word);
            i = j;
            continue;
        }

        out.push(ch);
        i += 1;
    }

    out
}

fn try_rewrite_ref_at(
    chars: &[char],
    start: usize,
    should_shift: bool,
    op: RefShiftOp,
) -> Option<(usize, String)> {
    let mut j = start;
    while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '$') {
        j += 1;
    }
    let w1: String = chars[start..j].iter().collect();
    let (r1, c1, abs_r1, abs_c1) = parse_cell_address_flags(&w1)?;

    // Check for range `w1:w2`
    if j < chars.len() && chars[j] == ':' {
        let mut k = j + 1;
        while k < chars.len() && (chars[k].is_alphanumeric() || chars[k] == '$') {
            k += 1;
        }
        let w2: String = chars[j + 1..k].iter().collect();
        if let Some((r2, c2, abs_r2, abs_c2)) = parse_cell_address_flags(&w2) {
            if !should_shift {
                return Some((k - start, format!("{w1}:{w2}")));
            }
            let min_r = r1.min(r2);
            let max_r = r1.max(r2);
            let min_c = c1.min(c2);
            let max_c = c1.max(c2);
            return match apply_shift_range(min_r, min_c, max_r, max_c, op) {
                Some((nr1, nc1, nr2, nc2)) => Some((
                    k - start,
                    format!(
                        "{}:{}",
                        format_cell_address_flags(nr1, nc1, abs_r1, abs_c1),
                        format_cell_address_flags(nr2, nc2, abs_r2, abs_c2)
                    ),
                )),
                None => Some((k - start, "#REF!".to_owned())),
            };
        }
    }

    if !should_shift {
        return Some((j - start, w1));
    }
    match apply_shift_single(r1, c1, op) {
        Some((nr, nc)) => Some((j - start, format_cell_address_flags(nr, nc, abs_r1, abs_c1))),
        None => Some((j - start, "#REF!".to_owned())),
    }
}

/// Rewrite standalone named-range identifier occurrences in `formula` when renamed.
pub fn rewrite_formula_name_ref(formula: &str, old_name: &str, new_name: &str) -> String {
    if !formula.trim_start().starts_with('=') || old_name.eq_ignore_ascii_case(new_name) {
        return formula.to_owned();
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::with_capacity(formula.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' || ch == '\'' {
            let end = scan_string_literal(&chars, i, ch);
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        if ch == '[' {
            let end = scan_bracket_spec(&chars, i);
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let next_ch = chars.get(i).copied();
            if word.eq_ignore_ascii_case(old_name)
                && !matches!(next_ch, Some('(' | '!'))
                && parse_cell_address(&word).is_none()
            {
                out.push_str(new_name);
            } else {
                out.push_str(&word);
            }
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellTraceResult {
    pub target: String,
    pub precedents: Vec<String>,
    pub dependents: Vec<String>,
    pub cycles: Vec<String>,
}

fn collect_expr_precedents(
    state: &EngineState,
    current_sheet: &str,
    expr: &Expr,
    out: &mut std::collections::BTreeSet<String>,
    visited_names: &mut HashSet<String>,
) {
    match expr {
        Expr::Literal(_) => {}
        Expr::CellRef { sheet, row, col } => {
            let sh = sheet.as_deref().unwrap_or(current_sheet);
            out.insert(format!("{sh}!{}", format_cell_address(*row, *col)));
        }
        Expr::RangeRef {
            sheet,
            r1,
            c1,
            r2,
            c2,
        } => {
            let sh = sheet.as_deref().unwrap_or(current_sheet);
            // Expand small ranges into individual cells (cap at 512 for safety)
            let count = (*r2 - *r1 + 1) as u64 * (*c2 - *c1 + 1) as u64;
            if count <= 512 {
                for r in *r1..=*r2 {
                    for c in *c1..=*c2 {
                        out.insert(format!("{sh}!{}", format_cell_address(r, c)));
                    }
                }
            } else {
                out.insert(format!(
                    "{sh}!{}:{}",
                    format_cell_address(*r1, *c1),
                    format_cell_address(*r2, *c2)
                ));
            }
        }
        Expr::NameRef(name) => {
            let key = name.to_ascii_uppercase();
            if visited_names.insert(key.clone()) {
                if let Some((eval_sh, ref_expr)) =
                    state.resolve_named_range(Some(current_sheet), name)
                {
                    let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
                    let sh = if eval_sh.is_empty() {
                        current_sheet
                    } else {
                        eval_sh.as_str()
                    };
                    if let Ok(parsed) = parse_formula_expr(body) {
                        collect_expr_precedents(state, sh, &parsed, out, visited_names);
                    }
                }
                visited_names.remove(&key);
            }
        }
        Expr::SheetNameRef { sheet, name } => {
            let key = format!(
                "{}!{}",
                sheet.to_ascii_uppercase(),
                name.to_ascii_uppercase()
            );
            if visited_names.insert(key.clone()) {
                if let Some((eval_sh, ref_expr)) =
                    state.resolve_named_range(Some(sheet.as_str()), name)
                {
                    let body = ref_expr.trim().strip_prefix('=').unwrap_or(ref_expr.trim());
                    let sh = if eval_sh.is_empty() {
                        sheet.as_str()
                    } else {
                        eval_sh.as_str()
                    };
                    if let Ok(parsed) = parse_formula_expr(body) {
                        collect_expr_precedents(state, sh, &parsed, out, visited_names);
                    }
                }
                visited_names.remove(&key);
            }
        }
        Expr::StructRef { table, spec } => {
            if let Ok(resolved) = state.resolve_struct_ref(table, spec) {
                collect_expr_precedents(state, current_sheet, &resolved, out, visited_names);
            }
        }
        Expr::Unary { expr, .. } => {
            collect_expr_precedents(state, current_sheet, expr, out, visited_names);
        }
        Expr::Binary { left, right, .. } => {
            collect_expr_precedents(state, current_sheet, left, out, visited_names);
            collect_expr_precedents(state, current_sheet, right, out, visited_names);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                collect_expr_precedents(state, current_sheet, arg, out, visited_names);
            }
        }
    }
}

/// Trace direct precedents and dependents of `(sheet, row, col)` across the entire workbook.
pub fn trace_cell_deps(
    req: &WorkbookCalcRequest,
    target_sheet: &str,
    target_row: u32,
    target_col: u32,
) -> CellTraceResult {
    let target_key = format!(
        "{target_sheet}!{}",
        format_cell_address(target_row, target_col)
    );
    let eval_resp = evaluate_workbook(req);

    let mut sheet_ids: HashMap<String, usize> = HashMap::with_capacity(req.sheets.len());
    let mut sheet_cells: Vec<HashMap<(u32, u32), CalcCellInput>> =
        Vec::with_capacity(req.sheets.len());
    let mut hidden_map: HashMap<String, HashSet<u32>> = HashMap::new();
    let mut filtered_map: HashMap<String, HashSet<u32>> = HashMap::new();
    for s in &req.sheets {
        let sid = match sheet_ids.get(&s.name) {
            Some(&id) => id,
            None => {
                let id = sheet_cells.len();
                sheet_ids.insert(s.name.clone(), id);
                sheet_cells.push(HashMap::with_capacity(s.cells.len()));
                id
            }
        };
        let entry = &mut sheet_cells[sid];
        for c in &s.cells {
            entry.insert((c.row, c.col), c.clone());
        }
        hidden_map.insert(s.name.clone(), s.hidden_rows.iter().copied().collect());
        filtered_map.insert(s.name.clone(), s.filtered_rows.iter().copied().collect());
    }
    let mut state = EngineState {
        date_system: req.date_system,
        fixed_clock_serial: req.fixed_clock_serial,
        sheet_ids,
        sheet_cells,
        sheet_hidden_rows: hidden_map,
        sheet_filtered_rows: filtered_map,
        named_ranges: req.named_ranges.clone(),
        tables: req.tables.clone(),
        cache: HashMap::new(),
        spill_values: HashMap::new(),
        visiting: HashSet::new(),
        visiting_names: HashSet::new(),
        local_bindings: Vec::new(),
        current_row: 0,
        cycles: Vec::new(),
    };

    let mut precedents = std::collections::BTreeSet::new();
    let mut dependents = std::collections::BTreeSet::new();

    for s in &req.sheets {
        for c in &s.cells {
            let Some(formula) = c.formula.as_deref() else {
                continue;
            };
            let body = formula.trim().strip_prefix('=').unwrap_or(formula.trim());
            let Ok(expr) = parse_formula_expr(body) else {
                continue;
            };
            state.current_row = c.row;
            let mut cell_precs = std::collections::BTreeSet::new();
            let mut vnames = HashSet::new();
            collect_expr_precedents(&state, &s.name, &expr, &mut cell_precs, &mut vnames);

            let cell_key = format!("{}!{}", s.name, format_cell_address(c.row, c.col));
            if cell_key == target_key {
                precedents.extend(cell_precs.iter().cloned());
            }
            if cell_precs.contains(&target_key) {
                dependents.insert(cell_key);
            }
        }
    }

    CellTraceResult {
        target: target_key,
        precedents: precedents.into_iter().collect(),
        dependents: dependents.into_iter().collect(),
        cycles: eval_resp.cycles,
    }
}

/// Evaluate all cells in a workbook request deterministically.
pub fn evaluate_workbook(req: &WorkbookCalcRequest) -> WorkbookCalcResponse {
    let mut sheet_ids: HashMap<String, usize> = HashMap::with_capacity(req.sheets.len());
    let mut sheet_cells: Vec<HashMap<(u32, u32), CalcCellInput>> =
        Vec::with_capacity(req.sheets.len());
    let mut hidden_map: HashMap<String, HashSet<u32>> = HashMap::new();
    let mut filtered_map: HashMap<String, HashSet<u32>> = HashMap::new();
    let total_input_cells: usize = req.sheets.iter().map(|s| s.cells.len()).sum();
    let mut ordered_cells: Vec<(usize, String, u32, u32, Option<String>)> =
        Vec::with_capacity(total_input_cells);
    for s in &req.sheets {
        let sid = match sheet_ids.get(&s.name) {
            Some(&id) => id,
            None => {
                let id = sheet_cells.len();
                sheet_ids.insert(s.name.clone(), id);
                sheet_cells.push(HashMap::with_capacity(s.cells.len()));
                id
            }
        };
        let entry = &mut sheet_cells[sid];
        for c in &s.cells {
            entry.insert((c.row, c.col), c.clone());
            ordered_cells.push((sid, s.name.clone(), c.row, c.col, c.formula.clone()));
        }
        hidden_map.insert(s.name.clone(), s.hidden_rows.iter().copied().collect());
        filtered_map.insert(s.name.clone(), s.filtered_rows.iter().copied().collect());
    }

    let mut state = EngineState {
        date_system: req.date_system,
        fixed_clock_serial: req.fixed_clock_serial,
        sheet_ids,
        sheet_cells,
        sheet_hidden_rows: hidden_map,
        sheet_filtered_rows: filtered_map,
        named_ranges: req.named_ranges.clone(),
        tables: req.tables.clone(),
        cache: HashMap::with_capacity(total_input_cells),
        spill_values: HashMap::new(),
        visiting: HashSet::new(),
        visiting_names: HashSet::new(),
        local_bindings: Vec::new(),
        current_row: 0,
        cycles: Vec::new(),
    };

    let mut outputs = Vec::with_capacity(ordered_cells.len());
    let mut spill_shapes: HashMap<(usize, u32, u32), (u32, u32)> = HashMap::new();
    let mut spilled_outputs: Vec<CalcCellOutput> = Vec::new();

    for (sid, sheet, row, col, formula) in &ordered_cells {
        let mut is_multi_spill = false;
        if let Some(f) = formula.as_deref() {
            let trimmed = f.trim();
            let body = trimmed.strip_prefix('=').unwrap_or(trimmed);
            if let Ok(expr) = parse_formula_expr(body)
                && matches!(
                    &expr,
                    Expr::Call { name, .. }
                        if matches!(
                            name.as_str(),
                            "FILTER" | "SORT" | "UNIQUE" | "SEQUENCE" | "XLOOKUP" | "INDEX" | "LET"
                        )
                )
            {
                let key = (*sid, *row, *col);
                let prev_row = state.current_row;
                state.current_row = *row;
                let arr_res = state.eval_to_array(sheet, &expr);
                state.current_row = prev_row;
                match arr_res {
                    Ok(arr) if arr.rows * arr.cols > 1 => {
                        is_multi_spill = true;
                        let mut blocked = false;
                        for dr in 0..arr.rows {
                            for dc in 0..arr.cols {
                                if dr == 0 && dc == 0 {
                                    continue;
                                }
                                let tr = *row + dr as u32;
                                let tc = *col + dc as u32;
                                let occupied_input =
                                    state.sheet_cells[*sid].get(&(tr, tc)).is_some_and(|c| {
                                        c.formula.is_some()
                                            || c.raw
                                                .as_deref()
                                                .is_some_and(|s| !s.trim().is_empty())
                                            || c.value
                                                .as_ref()
                                                .is_some_and(|v| !matches!(v, CellValue::Empty))
                                    });
                                let occupied_spill =
                                    state.spill_values.contains_key(&(*sid, tr, tc));
                                if occupied_input || occupied_spill {
                                    blocked = true;
                                    break;
                                }
                            }
                            if blocked {
                                break;
                            }
                        }
                        if blocked {
                            state.cache.insert(key, CellValue::Error(CalcError::Spill));
                        } else {
                            let anchor_addr = format_cell_address(*row, *col);
                            spill_shapes.insert(key, (arr.rows as u32, arr.cols as u32));
                            state.cache.insert(key, arr.data[0].clone());
                            for dr in 0..arr.rows {
                                for dc in 0..arr.cols {
                                    if dr == 0 && dc == 0 {
                                        continue;
                                    }
                                    let tr = *row + dr as u32;
                                    let tc = *col + dc as u32;
                                    let val = arr.data[dr * arr.cols + dc].clone();
                                    let disp = val.display_string();
                                    state.cache.remove(&(*sid, tr, tc));
                                    state
                                        .spill_values
                                        .insert((*sid, tr, tc), (val.clone(), anchor_addr.clone()));
                                    spilled_outputs.push(CalcCellOutput {
                                        sheet: sheet.clone(),
                                        row: tr,
                                        col: tc,
                                        address: format_cell_address(tr, tc),
                                        formula: None,
                                        value: val,
                                        display_text: disp,
                                        spill_shape: None,
                                        spilled_from: Some(anchor_addr.clone()),
                                    });
                                }
                            }
                        }
                    }
                    Ok(arr) => {
                        is_multi_spill = true;
                        let val = arr.data.into_iter().next().unwrap_or(CellValue::Empty);
                        state.cache.insert(key, val);
                    }
                    Err(e) => {
                        is_multi_spill = true;
                        state.cache.insert(key, CellValue::Error(e));
                    }
                }
            }
        }
        if !is_multi_spill {
            let _ = state.eval_cell(sheet, *row, *col);
        }
    }

    for (sid, sheet, row, col, formula) in ordered_cells {
        let value = state.eval_cell(&sheet, row, col);
        let display_text = value.display_string();
        let spill_shape = spill_shapes.get(&(sid, row, col)).copied();
        outputs.push(CalcCellOutput {
            sheet,
            row,
            col,
            address: format_cell_address(row, col),
            formula,
            value,
            display_text,
            spill_shape,
            spilled_from: None,
        });
    }
    outputs.extend(spilled_outputs);

    WorkbookCalcResponse {
        engine_version: ENGINE_VERSION,
        date_system: req.date_system,
        cells: outputs,
        cycles: state.cycles,
    }
}

/// JSON entrypoint shared by native tests and WASM ABI.
pub fn evaluate_workbook_json(input_json: &str) -> String {
    match serde_json::from_str::<WorkbookCalcRequest>(input_json) {
        Ok(req) => {
            let resp = evaluate_workbook(&req);
            serde_json::to_string(&resp).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
        }
        Err(e) => format!("{{\"error\":\"invalid_request: {e}\"}}"),
    }
}

// =========================================================================
// WebAssembly Linear-Memory FFI (compiled ONLY for wasm32-unknown-unknown)
// =========================================================================

#[cfg(target_arch = "wasm32")]
mod wasm_abi {
    use super::{ENGINE_VERSION, evaluate_workbook_json};
    use std::slice;

    #[unsafe(no_mangle)]
    pub extern "C" fn nk_wb_engine_version() -> u32 {
        ENGINE_VERSION
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn nk_alloc(len: usize) -> *mut u8 {
        if len == 0 {
            return std::ptr::NonNull::<u8>::dangling().as_ptr();
        }
        let boxed: Box<[u8]> = vec![0u8; len].into_boxed_slice();
        Box::into_raw(boxed) as *mut u8
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nk_free(ptr: *mut u8, len: usize) {
        if !ptr.is_null() && len > 0 {
            unsafe {
                let slice_ptr = std::ptr::slice_from_raw_parts_mut(ptr, len);
                drop(Box::from_raw(slice_ptr));
            }
        }
    }

    /// Evaluates UTF-8 JSON request at `(ptr, len)`.
    /// Returns packed `((out_ptr as u64) << 32) | (out_len as u64)`.
    /// Caller must free `(out_ptr, out_len)` via `nk_free`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nk_wb_eval_json(ptr: *const u8, len: usize) -> u64 {
        let input_bytes = if ptr.is_null() || len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(ptr, len) }
        };
        let input_str = std::str::from_utf8(input_bytes).unwrap_or("{}");
        let out_boxed: Box<[u8]> = evaluate_workbook_json(input_str)
            .into_bytes()
            .into_boxed_slice();
        let out_len = out_boxed.len() as u64;
        let out_ptr = if out_len == 0 {
            std::ptr::NonNull::<u8>::dangling().as_ptr() as u64
        } else {
            (Box::into_raw(out_boxed) as *mut u8) as u64
        };
        (out_ptr << 32) | out_len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_arithmetic_dates_and_errors_match_excel() {
        let req = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: Some(46371),
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "Sheet1".to_owned(),
                hidden_rows: vec![],
                filtered_rows: vec![],
                cells: vec![
                    CalcCellInput {
                        row: 0,
                        col: 0,
                        raw: Some("10".into()),
                        formula: None,
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 1,
                        raw: Some("20.5".into()),
                        formula: None,
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 2,
                        raw: None,
                        formula: Some("=A1+B1*2".into()),
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 3,
                        raw: None,
                        formula: Some("=10/0".into()),
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 4,
                        raw: None,
                        formula: Some("=IFERROR(D1,99)".into()),
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 5,
                        raw: None,
                        formula: Some("=\"abc\"+1".into()),
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 6,
                        raw: None,
                        formula: Some("=DATE(2026,12,15)".into()),
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 7,
                        raw: None,
                        formula: Some("=ROUND(0.1+0.2,2)".into()),
                        value: None,
                    },
                ],
            }],
        };
        let resp = evaluate_workbook(&req);
        assert_eq!(resp.engine_version, ENGINE_VERSION);
        assert!(resp.cycles.is_empty());
        assert_eq!(resp.cells[2].value, CellValue::Number(51.0));
        assert_eq!(resp.cells[3].value, CellValue::Error(CalcError::Div0));
        assert_eq!(resp.cells[4].value, CellValue::Number(99.0));
        assert_eq!(resp.cells[5].value, CellValue::Error(CalcError::Value));
        assert_eq!(resp.cells[6].value, CellValue::Number(46371.0));
        assert_eq!(resp.cells[7].value, CellValue::Number(0.3));
    }

    #[test]
    fn date_1904_system_matches_excel_reference() {
        assert_eq!(
            ymd_to_serial(2026, 12, 15, DateSystem::Date1900).unwrap(),
            46371
        );
        assert_eq!(
            ymd_to_serial(2026, 12, 15, DateSystem::Date1904).unwrap(),
            44909
        );
        assert_eq!(
            serial_to_ymd(46371, DateSystem::Date1900).unwrap(),
            (2026, 12, 15)
        );
        assert_eq!(
            serial_to_ymd(44909, DateSystem::Date1904).unwrap(),
            (2026, 12, 15)
        );
    }

    #[test]
    fn detects_circular_reference() {
        let req = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "CircularRef".to_owned(),
                hidden_rows: vec![],
                filtered_rows: vec![],
                cells: vec![
                    CalcCellInput {
                        row: 0,
                        col: 0,
                        raw: None,
                        formula: Some("=B1+1".into()),
                        value: None,
                    },
                    CalcCellInput {
                        row: 0,
                        col: 1,
                        raw: None,
                        formula: Some("=A1+1".into()),
                        value: None,
                    },
                ],
            }],
        };
        let resp = evaluate_workbook(&req);
        assert!(!resp.cycles.is_empty());
        assert_eq!(resp.cells[0].value, CellValue::Error(CalcError::Ref));
    }

    #[test]
    fn named_ranges_structured_refs_relocation_and_tracing() {
        // Test relative / absolute / mixed reference translation
        assert_eq!(
            translate_formula_refs("=A1+$B$2+C$3+$D4", 2, 1),
            "=B3+$B$2+D$3+$D6"
        );
        assert_eq!(translate_formula_refs("=A1", -1, 0), "=#REF!");

        // Test insert/delete row/col ref shifting (shifts both relative & absolute)
        assert_eq!(
            shift_formula_refs_for_edit(
                "=SUM($A$2:A5)+Sheet2!B2",
                "Sheet1",
                "Sheet1",
                RefShiftOp::InsertRows { at: 1, count: 2 }
            ),
            "=SUM($A$4:A7)+Sheet2!B2"
        );
        assert_eq!(
            shift_formula_refs_for_edit(
                "=Sheet1!$B$2+1",
                "Summary",
                "Sheet1",
                RefShiftOp::DeleteRows { at: 1, count: 1 }
            ),
            "=#REF!+1"
        );
        assert_eq!(
            rewrite_formula_name_ref("=SUM(Prices)*TaxRate", "Prices", "UnitPrices"),
            "=SUM(UnitPrices)*TaxRate"
        );

        // Test named ranges + structured table refs + cross-sheet tracing
        let req = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![
                CalcNamedRange {
                    name: "TaxRate".into(),
                    scope_sheet: None,
                    ref_expr: "=Params!$A$1".into(),
                },
                CalcNamedRange {
                    name: "Amounts".into(),
                    scope_sheet: None,
                    ref_expr: "=Orders!$B$2:$B$3".into(),
                },
            ],
            tables: vec![CalcTableDef {
                name: "Orders".into(),
                sheet: "Orders".into(),
                r1: 0,
                c1: 0,
                r2: 2,
                c2: 2,
                columns: vec!["Item".into(), "Amount".into(), "WithTax".into()],
                has_header: true,
            }],
            sheets: vec![
                CalcSheetInput {
                    name: "Params".into(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                    cells: vec![CalcCellInput {
                        row: 0,
                        col: 0,
                        raw: Some("0.1".into()),
                        formula: None,
                        value: None,
                    }],
                },
                CalcSheetInput {
                    name: "Orders".into(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                    cells: vec![
                        CalcCellInput {
                            row: 0,
                            col: 0,
                            raw: Some("Item".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 0,
                            col: 1,
                            raw: Some("Amount".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 0,
                            col: 2,
                            raw: Some("WithTax".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 1,
                            col: 0,
                            raw: Some("CPU".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 1,
                            col: 1,
                            raw: Some("100".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 1,
                            col: 2,
                            raw: None,
                            formula: Some("=Orders[@Amount]*(1+TaxRate)".into()),
                            value: None,
                        },
                        CalcCellInput {
                            row: 2,
                            col: 0,
                            raw: Some("RAM".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 2,
                            col: 1,
                            raw: Some("200".into()),
                            formula: None,
                            value: None,
                        },
                        CalcCellInput {
                            row: 2,
                            col: 2,
                            raw: None,
                            formula: Some("=Orders[@Amount]*(1+TaxRate)".into()),
                            value: None,
                        },
                    ],
                },
                CalcSheetInput {
                    name: "Summary".into(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                    cells: vec![
                        CalcCellInput {
                            row: 0,
                            col: 0,
                            raw: None,
                            formula: Some("=SUM(Amounts)".into()),
                            value: None,
                        },
                        CalcCellInput {
                            row: 0,
                            col: 1,
                            raw: None,
                            formula: Some("=SUM(Orders[WithTax])".into()),
                            value: None,
                        },
                    ],
                },
            ],
        };
        let resp = evaluate_workbook(&req);
        assert!(resp.cycles.is_empty());
        let get_num = |sh: &str, addr: &str| -> f64 {
            match resp
                .cells
                .iter()
                .find(|c| c.sheet == sh && c.address == addr)
                .unwrap()
                .value
            {
                CellValue::Number(n) => n,
                ref other => panic!("expected number at {sh}!{addr}, got {other:?}"),
            }
        };
        assert!((get_num("Orders", "C2") - 110.0).abs() < 1e-12);
        assert!((get_num("Orders", "C3") - 220.0).abs() < 1e-12);
        assert!((get_num("Summary", "A1") - 300.0).abs() < 1e-12);
        assert!((get_num("Summary", "B1") - 330.0).abs() < 1e-12);

        let trace = trace_cell_deps(&req, "Orders", 1, 1);
        assert!(trace.dependents.contains(&"Orders!C2".to_owned()));
        assert!(trace.dependents.contains(&"Summary!A1".to_owned()));
        let trace_c2 = trace_cell_deps(&req, "Orders", 1, 2);
        assert!(trace_c2.precedents.contains(&"Orders!B2".to_owned()));
        assert!(trace_c2.precedents.contains(&"Params!A1".to_owned()));
    }

    #[test]
    fn t087_ref_01_conditional_stats_pre_and_post_exact() {
        let cell_raw = |r: u32, c: u32, raw: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(raw.to_owned()),
            formula: None,
            value: None,
        };
        let cell_f = |r: u32, c: u32, f: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(f.to_owned()),
            formula: Some(f.to_owned()),
            value: None,
        };
        let mut cells = vec![
            cell_raw(0, 0, "Dept"),
            cell_raw(0, 1, "Region"),
            cell_raw(0, 2, "Score"),
            cell_raw(0, 3, "Amount"),
            cell_raw(0, 4, "Active"),
            // Row 2 (idx 1)
            cell_raw(1, 0, "Eng"),
            cell_raw(1, 1, "East"),
            cell_raw(1, 2, "92"),
            cell_raw(1, 3, "120.5"),
            cell_raw(1, 4, "TRUE"),
            // Row 3 (idx 2)
            cell_raw(2, 0, "Eng"),
            cell_raw(2, 1, "West"),
            cell_raw(2, 2, "78"),
            cell_raw(2, 3, "80.25"),
            cell_raw(2, 4, "TRUE"),
            // Row 4 (idx 3) - hidden in pre
            cell_raw(3, 0, "Ops"),
            cell_raw(3, 1, "East"),
            cell_raw(3, 2, "65"),
            cell_raw(3, 3, "200"),
            cell_raw(3, 4, "FALSE"),
            // Row 5 (idx 4)
            cell_raw(4, 0, "Ops"),
            cell_raw(4, 1, "East"),
            cell_raw(4, 2, "88"),
            cell_raw(4, 3, "150.75"),
            cell_raw(4, 4, "TRUE"),
            // Row 6 (idx 5)
            cell_raw(5, 0, "Fin"),
            cell_raw(5, 1, "West"),
            cell_raw(5, 2, "50"),
            cell_raw(5, 3, "95"),
            cell_raw(5, 4, "TRUE"),
            // Row 7 (idx 6) - C7 empty
            cell_raw(6, 0, "Eng"),
            cell_raw(6, 1, "East"),
            cell_raw(6, 3, "60"),
            cell_raw(6, 4, "TRUE"),
            // H2..H21 (col 7, rows 1..=20)
            cell_f(
                1,
                7,
                "=IF(C2>=90,\"A\",IF(C2>=75,\"B\",IF(C2>=60,\"C\",\"D\")))",
            ),
            cell_f(
                2,
                7,
                "=IF(C6>=90,\"A\",IF(C6>=75,\"B\",IF(C6>=60,\"C\",\"D\")))",
            ),
            cell_f(
                3,
                7,
                "=IFS(C3>=90,\"A\",C3>=75,\"B\",C3>=60,\"C\",TRUE,\"D\")",
            ),
            cell_f(4, 7, "=AND(A2=\"Eng\",C2>80,E2)"),
            cell_f(5, 7, "=OR(A4=\"Eng\",D4>=200)"),
            cell_f(6, 7, "=AND(A4=\"Ops\",E4)"),
            cell_f(7, 7, "=IFERROR(10/0,\"SAFE_FALLBACK\")"),
            cell_f(8, 7, "=IFERROR(D2*2,0)"),
            cell_f(9, 7, "=10/0"),
            cell_f(10, 7, "=\"abc\"+1"),
            cell_f(11, 7, "=IF(ISBLANK(C7),\"EMPTY\",C7+1)"),
            cell_f(12, 7, "=C7+10"),
            cell_f(13, 7, "=SUMIFS(D2:D7,A2:A7,\"Eng\",B2:B7,\"East\")"),
            cell_f(14, 7, "=COUNTIFS(A2:A7,\"Eng\",E2:E7,TRUE)"),
            cell_f(15, 7, "=AVERAGEIFS(D2:D7,B2:B7,\"East\",E2:E7,TRUE)"),
            cell_f(16, 7, "=SUMPRODUCT((A2:A7=\"Eng\")*D2:D7)"),
            cell_f(17, 7, "=SUBTOTAL(9,D2:D7)"),
            cell_f(18, 7, "=SUBTOTAL(109,D2:D7)"),
            cell_f(19, 7, "=SUBTOTAL(103,A2:A7)"),
            cell_f(20, 7, "=SUBTOTAL(101,D2:D7)"),
        ];

        let req_pre = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "CondStats".into(),
                hidden_rows: vec![3], // Row 4 hidden
                filtered_rows: vec![],
                cells: cells.clone(),
            }],
        };
        let pre = evaluate_workbook(&req_pre);
        let get = |resp: &WorkbookCalcResponse, addr: &str| {
            resp.cells
                .iter()
                .find(|c| c.address == addr)
                .unwrap()
                .value
                .clone()
        };
        let assert_num = |resp: &WorkbookCalcResponse, addr: &str, exp: f64| match get(resp, addr) {
            CellValue::Number(n) => assert!((n - exp).abs() < 1e-9, "{addr}: got {n}, exp {exp}"),
            other => panic!("{addr}: expected number {exp}, got {other:?}"),
        };

        assert_eq!(get(&pre, "H2"), CellValue::String("A".into()));
        assert_eq!(get(&pre, "H3"), CellValue::String("D".into()));
        assert_eq!(get(&pre, "H4"), CellValue::String("B".into()));
        assert_eq!(get(&pre, "H5"), CellValue::Bool(true));
        assert_eq!(get(&pre, "H6"), CellValue::Bool(true));
        assert_eq!(get(&pre, "H7"), CellValue::Bool(false));
        assert_eq!(get(&pre, "H8"), CellValue::String("SAFE_FALLBACK".into()));
        assert_num(&pre, "H9", 241.0);
        assert_eq!(get(&pre, "H10"), CellValue::Error(CalcError::Div0));
        assert_eq!(get(&pre, "H11"), CellValue::Error(CalcError::Value));
        assert_eq!(get(&pre, "H12"), CellValue::String("EMPTY".into()));
        assert_num(&pre, "H13", 10.0);
        assert_num(&pre, "H14", 180.5);
        assert_num(&pre, "H15", 3.0);
        assert_num(&pre, "H16", 110.41666666666667);
        assert_num(&pre, "H17", 260.75);
        assert_num(&pre, "H18", 706.5);
        assert_num(&pre, "H19", 506.5);
        assert_num(&pre, "H20", 5.0);
        assert_num(&pre, "H21", 101.3);

        // Mutate: D2 -> 250.5, C6 -> 82, E4 -> TRUE, Row 4 unhidden
        for c in &mut cells {
            if (c.row, c.col) == (1, 3) {
                c.raw = Some("250.5".into());
            }
            if (c.row, c.col) == (5, 2) {
                c.raw = Some("82".into());
            }
            if (c.row, c.col) == (3, 4) {
                c.raw = Some("TRUE".into());
            }
        }
        let req_post = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "CondStats".into(),
                hidden_rows: vec![],
                filtered_rows: vec![],
                cells,
            }],
        };
        let post = evaluate_workbook(&req_post);
        assert_eq!(get(&post, "H3"), CellValue::String("B".into()));
        assert_eq!(get(&post, "H7"), CellValue::Bool(true));
        assert_num(&post, "H9", 501.0);
        assert_num(&post, "H14", 310.5);
        assert_num(&post, "H15", 3.0);
        assert_num(&post, "H16", 165.3125);
        assert_num(&post, "H17", 390.75);
        assert_num(&post, "H18", 836.5);
        assert_num(&post, "H19", 836.5);
        assert_num(&post, "H20", 6.0);
        assert_num(&post, "H21", 139.41666666666666);
    }

    #[test]
    fn t088_ref_02_lookup_dynarray_pre_and_post_exact() {
        let raw = |r: u32, c: u32, s: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(s.to_owned()),
            formula: None,
            value: None,
        };
        let fm = |r: u32, c: u32, f: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(f.to_owned()),
            formula: Some(f.to_owned()),
            value: None,
        };
        let mut catalog = vec![
            raw(1, 0, "A100"),
            raw(1, 1, "服务器节点"),
            raw(1, 2, "120"),
            raw(2, 0, "B200"),
            raw(2, 1, "对象存储"),
            raw(2, 2, "45.5"),
            raw(3, 0, "C300"),
            raw(3, 1, "带宽包"),
            raw(3, 2, "88"),
            raw(4, 0, "D400"),
            raw(4, 1, "对象存储"),
            raw(4, 2, "45.5"),
            raw(5, 0, "E500"),
            raw(5, 1, "备份空间"),
            raw(5, 2, "30"),
        ];
        let mut lookup_dyn = vec![
            fm(1, 1, "=XLOOKUP(\"C300\",SkuCodes,SkuPrices,\"MISSING\")"),
            fm(2, 1, "=XLOOKUP(\"Z999\",SkuCodes,SkuPrices,\"MISSING\")"),
            fm(
                3,
                1,
                "=XLOOKUP(\"对象存储\",SkuNames,SkuCodes,\"NONE\",0,-1)",
            ),
            fm(4, 1, "=VLOOKUP(\"B200\",CatalogTable,3,FALSE)"),
            fm(5, 1, "=VLOOKUP(\"Z999\",CatalogTable,3,FALSE)"),
            fm(6, 1, "=INDEX(SkuNames,MATCH(\"E500\",SkuCodes,0))"),
            fm(7, 1, "=INDEX(SkuNames,MATCH(\"Z999\",SkuCodes,0))"),
            fm(1, 3, "=FILTER(SkuCodes,SkuPrices>=50,\"EMPTY\")"),
            fm(1, 5, "=SORT(SkuPrices,1,-1)"),
            fm(1, 7, "=UNIQUE(SkuNames)"),
            fm(1, 9, "=SEQUENCE(3,2,10,5)"),
            fm(1, 12, "=SEQUENCE(3,1,1,1)"),
            raw(2, 12, "BLOCKER"), // M3 blocks M2!
        ];
        let named_ranges = vec![
            CalcNamedRange {
                name: "SkuCodes".into(),
                scope_sheet: None,
                ref_expr: "=Catalog!$A$2:$A$6".into(),
            },
            CalcNamedRange {
                name: "SkuNames".into(),
                scope_sheet: None,
                ref_expr: "=Catalog!$B$2:$B$6".into(),
            },
            CalcNamedRange {
                name: "SkuPrices".into(),
                scope_sheet: None,
                ref_expr: "=Catalog!$C$2:$C$6".into(),
            },
            CalcNamedRange {
                name: "CatalogTable".into(),
                scope_sheet: None,
                ref_expr: "=Catalog!$A$2:$C$6".into(),
            },
        ];
        let req_pre = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: named_ranges.clone(),
            tables: vec![],
            sheets: vec![
                CalcSheetInput {
                    name: "Catalog".into(),
                    cells: catalog.clone(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
                CalcSheetInput {
                    name: "LookupDyn".into(),
                    cells: lookup_dyn.clone(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
            ],
        };
        let pre = evaluate_workbook(&req_pre);
        let get = |resp: &WorkbookCalcResponse, addr: &str| {
            resp.cells
                .iter()
                .find(|c| c.sheet == "LookupDyn" && c.address == addr)
                .unwrap()
                .value
                .clone()
        };
        assert_eq!(get(&pre, "B2"), CellValue::Number(88.0));
        assert_eq!(get(&pre, "B3"), CellValue::String("MISSING".into()));
        assert_eq!(get(&pre, "B4"), CellValue::String("D400".into()));
        assert_eq!(get(&pre, "B5"), CellValue::Number(45.5));
        assert_eq!(get(&pre, "B6"), CellValue::Error(CalcError::Na));
        assert_eq!(get(&pre, "B7"), CellValue::String("备份空间".into()));
        assert_eq!(get(&pre, "B8"), CellValue::Error(CalcError::Na));
        // Spills pre
        assert_eq!(get(&pre, "D2"), CellValue::String("A100".into()));
        assert_eq!(get(&pre, "D3"), CellValue::String("C300".into()));
        assert_eq!(get(&pre, "F2"), CellValue::Number(120.0));
        assert_eq!(get(&pre, "F6"), CellValue::Number(30.0));
        assert_eq!(get(&pre, "H2"), CellValue::String("服务器节点".into()));
        assert_eq!(get(&pre, "H5"), CellValue::String("备份空间".into()));
        assert_eq!(get(&pre, "J2"), CellValue::Number(10.0));
        assert_eq!(get(&pre, "K4"), CellValue::Number(35.0));
        // M2 blocked -> #SPILL!
        assert_eq!(get(&pre, "M2"), CellValue::Error(CalcError::Spill));

        // Post mutation: Catalog!C5 (D400 price) -> 99, remove M3 BLOCKER
        for c in &mut catalog {
            if (c.row, c.col) == (4, 2) {
                c.raw = Some("99".into());
            }
        }
        lookup_dyn.retain(|c| !(c.row == 2 && c.col == 12));
        let req_post = WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges,
            tables: vec![],
            sheets: vec![
                CalcSheetInput {
                    name: "Catalog".into(),
                    cells: catalog,
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
                CalcSheetInput {
                    name: "LookupDyn".into(),
                    cells: lookup_dyn,
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
            ],
        };
        let post = evaluate_workbook(&req_post);
        assert_eq!(get(&post, "D4"), CellValue::String("D400".into()));
        assert_eq!(get(&post, "F3"), CellValue::Number(99.0));
        assert_eq!(get(&post, "M2"), CellValue::Number(1.0));
        assert_eq!(get(&post, "M3"), CellValue::Number(2.0));
        assert_eq!(get(&post, "M4"), CellValue::Number(3.0));
    }

    #[test]
    fn t089_ref_03_and_ref_04_text_date_1900_and_1904_exact() {
        let raw = |r: u32, c: u32, s: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(s.to_owned()),
            formula: None,
            value: None,
        };
        let fm = |r: u32, c: u32, f: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(f.to_owned()),
            formula: Some(f.to_owned()),
            value: None,
        };

        // ref_03_text_date_1900 pre & post
        let mut cells3 = vec![
            fm(0, 1, "=DATE(2024,1,31)"),
            fm(1, 1, "=DATE(2025,12,31)"),
            fm(2, 1, "=DATE(2026,1,1)"),
            raw(3, 1, "1234.5"),
            raw(4, 1, "北京"),
            raw(5, 1, ""),
            raw(6, 1, "Shanghai"),
            fm(7, 1, "=DATE(2026,12,15)"),
            fm(1, 4, "=TEXT(B4,\"$#,##0.00\")"),
            fm(2, 4, "=TEXT(B2,\"yyyy-mm-dd\")"),
            fm(3, 4, "=TEXTJOIN(\" / \",TRUE,B5:B7)"),
            fm(4, 4, "=TEXTJOIN(\"-\",FALSE,B5:B7)"),
            fm(5, 4, "=DAYS(B2,B1)"),
            fm(6, 4, "=DATEDIF(B1,B2,\"M\")"),
            fm(7, 4, "=EOMONTH(B1,1)"),
            fm(8, 4, "=EOMONTH(B2,1)"),
            fm(9, 4, "=WORKDAY(DATE(2025,12,30),3,B3:B3)"),
            fm(10, 4, "=NETWORKDAYS(DATE(2025,12,29),DATE(2026,1,5),B3:B3)"),
            fm(11, 4, "=B8"),
        ];
        let pre3 = evaluate_workbook(&WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "TextDate1900".into(),
                cells: cells3.clone(),
                hidden_rows: vec![],
                filtered_rows: vec![],
            }],
        });
        let g = |resp: &WorkbookCalcResponse, addr: &str| {
            resp.cells
                .iter()
                .find(|c| c.address == addr)
                .unwrap()
                .value
                .clone()
        };
        assert_eq!(g(&pre3, "E2"), CellValue::String("$1,234.50".into()));
        assert_eq!(g(&pre3, "E3"), CellValue::String("2025-12-31".into()));
        assert_eq!(g(&pre3, "E4"), CellValue::String("北京 / Shanghai".into()));
        assert_eq!(g(&pre3, "E5"), CellValue::String("北京--Shanghai".into()));
        assert_eq!(g(&pre3, "E6"), CellValue::Number(700.0));
        assert_eq!(g(&pre3, "E7"), CellValue::Number(23.0));
        assert_eq!(g(&pre3, "E8"), CellValue::Number(45351.0));
        assert_eq!(g(&pre3, "E9"), CellValue::Number(46053.0));
        assert_eq!(g(&pre3, "E10"), CellValue::Number(46027.0));
        assert_eq!(g(&pre3, "E11"), CellValue::Number(5.0));
        assert_eq!(g(&pre3, "E12"), CellValue::Number(46371.0));

        // Mutate ref_03: B4 -> 9876.54, B6 -> "深圳", B2 -> =DATE(2026,2,28)
        for c in &mut cells3 {
            if (c.row, c.col) == (3, 1) {
                c.raw = Some("9876.54".into());
            }
            if (c.row, c.col) == (5, 1) {
                c.raw = Some("深圳".into());
            }
            if (c.row, c.col) == (1, 1) {
                c.formula = Some("=DATE(2026,2,28)".into());
            }
        }
        let post3 = evaluate_workbook(&WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "TextDate1900".into(),
                cells: cells3,
                hidden_rows: vec![],
                filtered_rows: vec![],
            }],
        });
        assert_eq!(g(&post3, "E2"), CellValue::String("$9,876.54".into()));
        assert_eq!(g(&post3, "E3"), CellValue::String("2026-02-28".into()));
        assert_eq!(
            g(&post3, "E4"),
            CellValue::String("北京 / 深圳 / Shanghai".into())
        );
        assert_eq!(
            g(&post3, "E5"),
            CellValue::String("北京-深圳-Shanghai".into())
        );
        assert_eq!(g(&post3, "E6"), CellValue::Number(759.0));
        assert_eq!(g(&post3, "E7"), CellValue::Number(24.0));
        assert_eq!(g(&post3, "E9"), CellValue::Number(46112.0));

        // ref_04_date_1904 pre & post
        let mut cells4 = vec![
            fm(0, 1, "=DATE(2024,1,31)"),
            fm(1, 1, "=DATE(2025,12,31)"),
            fm(2, 1, "=DATE(2026,12,15)"),
            fm(1, 4, "=B1"),
            fm(2, 4, "=EOMONTH(B1,1)"),
            fm(3, 4, "=EOMONTH(B2,1)"),
            fm(4, 4, "=WORKDAY(B2,2)"),
            fm(5, 4, "=DAYS(B2,B1)"),
            fm(6, 4, "=TEXT(B3,\"yyyy-mm-dd\")"),
        ];
        let pre4 = evaluate_workbook(&WorkbookCalcRequest {
            date_system: DateSystem::Date1904,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "Date1904".into(),
                cells: cells4.clone(),
                hidden_rows: vec![],
                filtered_rows: vec![],
            }],
        });
        assert_eq!(g(&pre4, "E2"), CellValue::Number(43860.0));
        assert_eq!(g(&pre4, "E3"), CellValue::Number(43889.0));
        assert_eq!(g(&pre4, "E4"), CellValue::Number(44591.0));
        assert_eq!(g(&pre4, "E5"), CellValue::Number(44562.0));
        assert_eq!(g(&pre4, "E6"), CellValue::Number(700.0));
        assert_eq!(g(&pre4, "E7"), CellValue::String("2026-12-15".into()));

        // Mutate ref_04: B1 -> =DATE(2025,1,31)
        cells4[0].formula = Some("=DATE(2025,1,31)".into());
        let post4 = evaluate_workbook(&WorkbookCalcRequest {
            date_system: DateSystem::Date1904,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![CalcSheetInput {
                name: "Date1904".into(),
                cells: cells4,
                hidden_rows: vec![],
                filtered_rows: vec![],
            }],
        });
        assert_eq!(g(&post4, "E2"), CellValue::Number(44226.0));
        assert_eq!(g(&post4, "E3"), CellValue::Number(44254.0));
        assert_eq!(g(&post4, "E6"), CellValue::Number(334.0));
    }

    #[test]
    fn t090_ref_05_numeric_financial_composite_pre_and_post_exact() {
        let raw = |r: u32, c: u32, s: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(s.to_owned()),
            formula: None,
            value: None,
        };
        let fm = |r: u32, c: u32, f: &str| CalcCellInput {
            row: r,
            col: c,
            raw: Some(f.to_owned()),
            formula: Some(f.to_owned()),
            value: None,
        };
        let mut large_range = Vec::new();
        for r in 1..=200u32 {
            large_range.push(raw(r, 0, &r.to_string()));
            let v = (f64::from(r) * 1.25 * 100.0).round() / 100.0;
            large_range.push(raw(r, 1, &format!("{v}")));
        }
        let mut fin_comp = vec![
            raw(1, 0, "-10000"),
            raw(2, 0, "3000"),
            raw(3, 0, "4200"),
            raw(4, 0, "6800"),
            raw(5, 0, "2500"),
            raw(1, 1, "1000"),
            raw(2, 1, "2000"),
            raw(3, 1, "3000"),
            raw(4, 1, "4000"),
            raw(5, 1, "5000"),
            raw(1, 2, "0.08"),
            raw(2, 2, "12"),
            raw(3, 2, "100000"),
            raw(1, 3, "10"),
            raw(1, 4, "20"),
            raw(2, 3, "30"),
            raw(2, 4, "40"),
            fm(1, 7, "=ROUND(0.1+0.2,2)"),
            fm(2, 7, "=ROUND(1234.565,2)"),
            fm(3, 7, "=ROUND(1234.56,-2)"),
            fm(4, 7, "=PMT(C2/12,C3*5,C4)"),
            fm(5, 7, "=NPV(C2,A3:A6)+A2"),
            fm(6, 7, "=IRR(A2:A6)"),
            fm(7, 7, "=IRR(B2:B6)"),
            fm(
                8,
                7,
                "=LET(r,C2/12,n,C3*5,p,PMT(r,n,C4),ROUND(ABS(p)*n-C4,2))",
            ),
            fm(9, 7, "=$D2+D$2+$D$2"),
            fm(10, 7, "=$D3+E$2+$D$2"),
            fm(11, 7, "=SUM(LargeRange!B2:B201)"),
            fm(
                12,
                7,
                "=LET(s,SUM(LargeRange!B2:B201),IF(s>20000,ROUND(s*0.1,2),0))",
            ),
        ];
        let pre = evaluate_workbook(&WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![
                CalcSheetInput {
                    name: "FinComp".into(),
                    cells: fin_comp.clone(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
                CalcSheetInput {
                    name: "LargeRange".into(),
                    cells: large_range.clone(),
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
            ],
        });
        let assert_num = |resp: &WorkbookCalcResponse, addr: &str, exp: f64| {
            let v = &resp
                .cells
                .iter()
                .find(|c| c.sheet == "FinComp" && c.address == addr)
                .unwrap()
                .value;
            match v {
                CellValue::Number(n) => {
                    assert!((n - exp).abs() < 1e-8, "{addr}: got {n}, exp {exp}")
                }
                other => panic!("{addr}: expected {exp}, got {other:?}"),
            }
        };
        assert_num(&pre, "H2", 0.3);
        assert_num(&pre, "H3", 1234.57);
        assert_num(&pre, "H4", 1200.0);
        assert_num(&pre, "H5", -2027.6394288413683);
        assert_num(&pre, "H6", 3614.2346939735526);
        assert_num(&pre, "H7", 0.2279812928274545);
        assert_eq!(
            pre.cells
                .iter()
                .find(|c| c.sheet == "FinComp" && c.address == "H8")
                .unwrap()
                .value,
            CellValue::Error(CalcError::Num)
        );
        assert_num(&pre, "H9", 21658.37);
        assert_num(&pre, "H10", 30.0);
        assert_num(&pre, "H11", 60.0);
        assert_num(&pre, "H12", 25125.0);
        assert_num(&pre, "H13", 2512.5);

        // Mutate: C2 -> 0.06, A4 -> 5200, LargeRange!B2 -> 1001.25
        for c in &mut fin_comp {
            if (c.row, c.col) == (1, 2) {
                c.raw = Some("0.06".into());
            }
            if (c.row, c.col) == (3, 0) {
                c.raw = Some("5200".into());
            }
        }
        for c in &mut large_range {
            if (c.row, c.col) == (1, 1) {
                c.raw = Some("1001.25".into());
            }
        }
        let post = evaluate_workbook(&WorkbookCalcRequest {
            date_system: DateSystem::Date1900,
            fixed_clock_serial: None,
            named_ranges: vec![],
            tables: vec![],
            sheets: vec![
                CalcSheetInput {
                    name: "FinComp".into(),
                    cells: fin_comp,
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
                CalcSheetInput {
                    name: "LargeRange".into(),
                    cells: large_range,
                    hidden_rows: vec![],
                    filtered_rows: vec![],
                },
            ],
        });
        assert_num(&post, "H5", -1933.2801529427916);
        assert_num(&post, "H6", 5147.8154500340315);
        assert_num(&post, "H7", 0.26260516039430315);
        assert_num(&post, "H9", 15996.81);
        assert_num(&post, "H12", 26125.0);
        assert_num(&post, "H13", 2612.5);
    }
}
