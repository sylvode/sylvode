//! Functions of the CEL subset.
//!
//! The evaluator runs with an empty `cel::Env`, so every named function resolves here. The standard
//! functions (`size`, `int`, `double`, `string`, `contains`, `startsWith`, `endsWith`, `matches`)
//! follow the cel-js 8.0.0 built-ins the browser uses; the SV functions are registered on both
//! sides from the same definitions (`cel-functions.ts`).

use std::sync::Arc;

use cel::extractors::This;
use cel::objects::{Key, Value};
use cel::{Context, ExecutionError};
use regex::Regex;
use rust_decimal::Decimal;
use time::OffsetDateTime;

use crate::decimal::compare_canonical_decimal;
use crate::limits::{MAX_TIMESTAMP, MIN_TIMESTAMP};
use crate::regex_subset::utf16_view;
use crate::text::{parse_iso_date, scalar_len};

type FnResult = Result<Value, ExecutionError>;

const SECONDS_PER_DAY: i64 = 86_400;

fn type_error(function: &str) -> ExecutionError {
    ExecutionError::function_error(function, "unsupported argument")
}

/// ECMAScript `String.prototype.trim` white space (`WhiteSpace` and `LineTerminator`).
pub const fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

fn size(This(v): This<Value>) -> FnResult {
    let n = match &v {
        Value::String(s) => scalar_len(s),
        Value::List(l) => l.len(),
        Value::Map(m) => m.map.len(),
        _ => return Err(type_error("size")),
    };
    i64::try_from(n).map(Value::Int).map_err(|_| type_error("size"))
}

/// cel-js `int(string)`: no surrounding white space, at most 20 UTF-16 units, no `0x`; then
/// ECMAScript `BigInt(string)` (empty is 0; `0b`, `0o`, `0X` prefixes; sign only for decimal) and
/// the int64 range.
fn int_from_string(s: &str) -> Option<i64> {
    if s.trim_matches(is_js_space) != s || s.encode_utf16().count() > 20 || s.contains("0x") {
        return None;
    }
    if s.is_empty() {
        return Some(0);
    }
    let (radix, digits) = match s.get(..2) {
        Some("0b" | "0B") => (2, s.get(2..)?),
        Some("0o" | "0O") => (8, s.get(2..)?),
        Some("0X") => (16, s.get(2..)?),
        _ => (10, s),
    };
    let (negative, digits) = if radix == 10 {
        match digits.as_bytes().first() {
            Some(b'-') => (true, digits.get(1..)?),
            Some(b'+') => (false, digits.get(1..)?),
            _ => (false, digits),
        }
    } else {
        (false, digits)
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let magnitude = i128::from_str_radix(digits, radix).ok()?;
    let value = if negative { -magnitude } else { magnitude };
    i64::try_from(value).ok()
}

fn int(This(v): This<Value>) -> FnResult {
    match &v {
        Value::Int(i) => Ok(Value::Int(*i)),
        Value::Float(f) => {
            let t = f.trunc();
            // i64::MAX as f64 rounds up to 2^63, so the upper bound is exclusive.
            #[allow(clippy::cast_precision_loss)]
            let in_range = t.is_finite() && t >= i64::MIN as f64 && t < i64::MAX as f64;
            if in_range {
                #[allow(clippy::cast_possible_truncation)]
                Ok(Value::Int(t as i64))
            } else {
                Err(type_error("int"))
            }
        }
        Value::String(s) => int_from_string(s).map(Value::Int).ok_or_else(|| type_error("int")),
        _ => Err(type_error("int")),
    }
}

/// cel-js `double(string)`: non-empty, no surrounding white space, the named infinities and NaN in
/// any case, otherwise ECMAScript `Number(string)`.
fn double_from_string(s: &str) -> Option<f64> {
    if s.is_empty() || s.trim_matches(is_js_space) != s {
        return None;
    }
    match s.to_lowercase().as_str() {
        "inf" | "+inf" | "infinity" | "+infinity" => return Some(f64::INFINITY),
        "-inf" | "-infinity" => return Some(f64::NEG_INFINITY),
        "nan" => return Some(f64::NAN),
        _ => {}
    }
    let radix = match s.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0b" | "0B") => Some(2),
        Some("0o" | "0O") => Some(8),
        _ => None,
    };
    if let Some(radix) = radix {
        let digits = s.get(2..)?;
        if digits.is_empty() {
            return None;
        }
        let mut value = 0.0_f64;
        for c in digits.chars() {
            value = value.mul_add(f64::from(radix), f64::from(c.to_digit(radix)?));
        }
        return Some(value);
    }
    // The named infinities are handled above; Rust also reads signed `nan`, which ECMAScript does not.
    s.parse::<f64>().ok().filter(|v| !v.is_nan())
}

fn double(This(v): This<Value>) -> FnResult {
    match &v {
        Value::Float(f) => Ok(Value::Float(*f)),
        #[allow(clippy::cast_precision_loss)]
        Value::Int(i) => Ok(Value::Float(*i as f64)),
        Value::String(s) => double_from_string(s)
            .map(Value::Float)
            .ok_or_else(|| type_error("double")),
        _ => Err(type_error("double")),
    }
}

/// ECMAScript `Number::toString` for a finite double, with cel-js spelling of the infinities.
pub fn format_double(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    if f == 0.0 {
        return "0".to_owned();
    }
    let sign = if f < 0.0 { "-" } else { "" };
    let sci = format!("{:e}", f.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exp: i64 = exp.parse().unwrap_or(0);
    let k = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let n = exp + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat(usize::try_from(n - k).unwrap_or(0)))
    } else if 0 < n && n <= 21 {
        let split = usize::try_from(n).unwrap_or(0);
        let (head, tail) = digits.split_at(split.min(digits.len()));
        format!("{head}.{tail}")
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat(usize::try_from(-n).unwrap_or(0)))
    } else {
        let e = n - 1;
        let e_sign = if e >= 0 { "+" } else { "-" };
        let (first, rest) = digits.split_at(1.min(digits.len()));
        if rest.is_empty() {
            format!("{first}e{e_sign}{}", e.abs())
        } else {
            format!("{first}.{rest}e{e_sign}{}", e.abs())
        }
    };
    format!("{sign}{body}")
}

fn string(This(v): This<Value>) -> FnResult {
    let s = match &v {
        Value::String(s) => return Ok(Value::String(s.clone())),
        Value::Int(i) => i.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Float(f) => format_double(*f),
        _ => return Err(type_error("string")),
    };
    Ok(Value::String(Arc::new(s)))
}

fn string_pair<'a>(function: &str, this: &'a Value, arg: &'a Value) -> Result<(&'a str, &'a str), ExecutionError> {
    match (this, arg) {
        (Value::String(a), Value::String(b)) => Ok((a.as_str(), b.as_str())),
        _ => Err(type_error(function)),
    }
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the cel function registry passes arguments by value"
)]
fn contains(This(this): This<Value>, arg: Value) -> FnResult {
    let (a, b) = string_pair("contains", &this, &arg)?;
    Ok(Value::Bool(a.contains(b)))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the cel function registry passes arguments by value"
)]
fn starts_with(This(this): This<Value>, arg: Value) -> FnResult {
    let (a, b) = string_pair("startsWith", &this, &arg)?;
    Ok(Value::Bool(a.starts_with(b)))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the cel function registry passes arguments by value"
)]
fn ends_with(This(this): This<Value>, arg: Value) -> FnResult {
    let (a, b) = string_pair("endsWith", &this, &arg)?;
    Ok(Value::Bool(a.ends_with(b)))
}

fn one_string(function: &str, v: &Value) -> Result<Arc<String>, ExecutionError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        _ => Err(type_error(function)),
    }
}

fn lower(This(v): This<Value>) -> FnResult {
    Ok(Value::String(Arc::new(one_string("lower", &v)?.to_lowercase())))
}

fn upper(This(v): This<Value>) -> FnResult {
    Ok(Value::String(Arc::new(one_string("upper", &v)?.to_uppercase())))
}

fn trim(This(v): This<Value>) -> FnResult {
    let s = one_string("trim", &v)?;
    Ok(Value::String(Arc::new(s.trim_matches(is_js_space).to_owned())))
}

#[allow(clippy::unnecessary_wraps, reason = "the cel function registry requires a `Result`")]
fn is_empty(This(v): This<Value>) -> FnResult {
    Ok(Value::Bool(match &v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::List(l) => l.is_empty(),
        Value::Map(m) => m.map.is_empty(),
        _ => false,
    }))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the cel function registry passes arguments by value"
)]
fn decimal_cmp(This(a): This<Value>, b: Value) -> FnResult {
    let (a, b) = string_pair("decimal_cmp", &a, &b)?;
    let ord = compare_canonical_decimal(a, b).ok_or_else(|| type_error("decimal_cmp"))?;
    Ok(Value::Int(ord as i64))
}

/// `YYYY-MM-DD` (years 0001..9999) at 00:00Z, in Unix seconds.
fn parse_date(s: &str) -> Option<i64> {
    parse_iso_date(s).map(|d| d.midnight().assume_utc().unix_timestamp())
}

fn date(This(v): This<Value>) -> FnResult {
    let s = one_string("date", &v)?;
    parse_date(&s).map(Value::Int).ok_or_else(|| type_error("date"))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the cel function registry passes arguments by value"
)]
fn days_between(This(a): This<Value>, b: Value) -> FnResult {
    match (&a, &b) {
        (Value::Int(a), Value::Int(b)) => b
            .checked_sub(*a)
            .map(|d| Value::Int(d / SECONDS_PER_DAY))
            .ok_or_else(|| type_error("days_between")),
        _ => Err(type_error("days_between")),
    }
}

fn utc(function: &str, v: &Value) -> Result<OffsetDateTime, ExecutionError> {
    match v {
        Value::Int(s) if (MIN_TIMESTAMP..=MAX_TIMESTAMP).contains(s) => {
            OffsetDateTime::from_unix_timestamp(*s).map_err(|_| type_error(function))
        }
        _ => Err(type_error(function)),
    }
}

fn get_full_year(This(v): This<Value>) -> FnResult {
    Ok(Value::Int(i64::from(utc("getFullYear", &v)?.year())))
}

fn get_month(This(v): This<Value>) -> FnResult {
    Ok(Value::Int(i64::from(u8::from(utc("getMonth", &v)?.month())) - 1))
}

fn get_date(This(v): This<Value>) -> FnResult {
    Ok(Value::Int(i64::from(utc("getDate", &v)?.day())))
}

fn get_day_of_week(This(v): This<Value>) -> FnResult {
    Ok(Value::Int(i64::from(
        utc("getDayOfWeek", &v)?.weekday().number_days_from_sunday(),
    )))
}

fn get_hours(This(v): This<Value>) -> FnResult {
    Ok(Value::Int(i64::from(utc("getHours", &v)?.hour())))
}

fn map_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    let Value::Map(m) = val else { return None };
    let lookup = Key::String(Arc::new(key.to_owned()));
    match m.map.get(&lookup) {
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn map_int(val: &Value, key: &str) -> Option<i64> {
    let Value::Map(m) = val else { return None };
    let lookup = Key::String(Arc::new(key.to_owned()));
    match m.map.get(&lookup) {
        Some(Value::Int(i)) => Some(*i),
        _ => None,
    }
}

/// Exact rational factor `(num, den)` relative to a dimension's canonical SI/base unit.
fn builtin_unit_factor(unit: &str) -> Option<(&'static str, i128, i128)> {
    Some(match unit {
        // mass (base: g)
        "mg" => ("mass", 1, 1000),
        "g" => ("mass", 1, 1),
        "kg" => ("mass", 1000, 1),
        "t" => ("mass", 1_000_000, 1),
        // volume (base: mL)
        "mL" => ("volume", 1, 1),
        "L" => ("volume", 1000, 1),
        "m3" => ("volume", 1_000_000, 1),
        // length (base: mm)
        "mm" => ("length", 1, 1),
        "cm" => ("length", 10, 1),
        "m" => ("length", 1000, 1),
        "km" => ("length", 1_000_000, 1),
        // area (base: m2)
        "cm2" => ("area", 1, 10_000),
        "m2" => ("area", 1, 1),
        "ha" => ("area", 10_000, 1),
        "km2" => ("area", 1_000_000, 1),
        // count (base: ea)
        "ea" => ("count", 1, 1),
        "box" => ("count", 12, 1),
        "pallet" => ("count", 144, 1),
        // concentration (base: mg/L)
        "ug/L" => ("concentration", 1, 1000),
        "mg/L" => ("concentration", 1, 1),
        "g/L" => ("concentration", 1000, 1),
        // scalar (base: 1)
        "1" => ("scalar", 1, 1),
        _ => return None,
    })
}

fn cel_qty(This(field_val): This<Value>, target_unit_val: Value) -> FnResult {
    let Value::String(target_unit) = target_unit_val else {
        return Err(type_error("qty"));
    };
    let target = target_unit.as_str();
    if map_str(&field_val, "type") != Some("quantity") {
        return Err(ExecutionError::function_error("qty", "expected quantity object"));
    }
    let dec_str =
        map_str(&field_val, "decimal").ok_or_else(|| ExecutionError::function_error("qty", "missing decimal"))?;
    let unit = map_str(&field_val, "unit").ok_or_else(|| ExecutionError::function_error("qty", "missing unit"))?;
    let base_unit = map_str(&field_val, "base_unit");
    let base_dec_str = map_str(&field_val, "base_decimal");

    if unit == target {
        let d = crate::checked_decimal(dec_str).map_err(|e| ExecutionError::function_error("qty", e))?;
        return Ok(Value::from(d.normalize().to_string()));
    }
    if base_unit == Some(target)
        && let Some(bd) = base_dec_str
    {
        let d = crate::checked_decimal(bd).map_err(|e| ExecutionError::function_error("qty", e))?;
        return Ok(Value::from(d.normalize().to_string()));
    }
    let Some((src_dim, src_num, src_den)) = builtin_unit_factor(unit) else {
        return Err(ExecutionError::function_error("qty", "unit_unsupported"));
    };
    let Some((dst_dim, dst_num, dst_den)) = builtin_unit_factor(target) else {
        return Err(ExecutionError::function_error("qty", "unit_unsupported"));
    };
    if src_dim != dst_dim {
        return Err(ExecutionError::function_error("qty", "unit_dimension_mismatch"));
    }
    let d = crate::checked_decimal(dec_str).map_err(|e| ExecutionError::function_error("qty", e))?;
    let num = Decimal::from(src_num)
        .checked_mul(Decimal::from(dst_den))
        .ok_or_else(|| ExecutionError::function_error("qty", "decimal_overflow"))?;
    let den = Decimal::from(src_den)
        .checked_mul(Decimal::from(dst_num))
        .ok_or_else(|| ExecutionError::function_error("qty", "decimal_overflow"))?;
    let converted = d
        .checked_mul(num)
        .and_then(|v| v.checked_div(den))
        .ok_or_else(|| ExecutionError::function_error("qty", "decimal_overflow"))?;
    Ok(Value::from(converted.normalize().to_string()))
}

fn map_i64_or_str(val: &Value, key: &str) -> Option<i64> {
    map_int(val, key).or_else(|| map_str(val, key).and_then(|s| s.parse::<i64>().ok()))
}

fn cel_elapsed_ms(This(field_val): This<Value>) -> FnResult {
    match map_str(&field_val, "type") {
        Some("datetime_range") => map_i64_or_str(&field_val, "elapsed_ms")
            .map(Value::Int)
            .ok_or_else(|| ExecutionError::function_error("elapsed_ms", "missing elapsed_ms")),
        Some("duration") => map_i64_or_str(&field_val, "ms")
            .map(Value::Int)
            .ok_or_else(|| ExecutionError::function_error("elapsed_ms", "missing ms")),
        Some("date_range") => map_i64_or_str(&field_val, "days")
            .and_then(|d| d.checked_mul(86_400_000))
            .map(Value::Int)
            .ok_or_else(|| ExecutionError::function_error("elapsed_ms", "missing days")),
        _ => Err(ExecutionError::function_error(
            "elapsed_ms",
            "expected datetime_range, duration, or date_range object",
        )),
    }
}

fn cel_ratio(This(field_val): This<Value>) -> FnResult {
    if map_str(&field_val, "type") != Some("percentage") {
        return Err(ExecutionError::function_error("ratio", "expected percentage object"));
    }
    let r = map_str(&field_val, "ratio").ok_or_else(|| ExecutionError::function_error("ratio", "missing ratio"))?;
    let d = crate::checked_decimal(r).map_err(|e| ExecutionError::function_error("ratio", e))?;
    Ok(Value::from(d.normalize().to_string()))
}

fn cel_code_of(This(field_val): This<Value>) -> FnResult {
    if map_str(&field_val, "type") != Some("coded_value") {
        return Err(ExecutionError::function_error("code_of", "expected coded_value object"));
    }
    map_str(&field_val, "code")
        .map(Value::from)
        .ok_or_else(|| ExecutionError::function_error("code_of", "missing code"))
}

fn cel_code_system(This(field_val): This<Value>) -> FnResult {
    if map_str(&field_val, "type") != Some("coded_value") {
        return Err(ExecutionError::function_error(
            "code_system",
            "expected coded_value object",
        ));
    }
    map_str(&field_val, "system")
        .map(Value::from)
        .ok_or_else(|| ExecutionError::function_error("code_system", "missing system"))
}

fn cel_code_version(This(field_val): This<Value>) -> FnResult {
    if map_str(&field_val, "type") != Some("coded_value") {
        return Err(ExecutionError::function_error(
            "code_version",
            "expected coded_value object",
        ));
    }
    map_str(&field_val, "version")
        .map(Value::from)
        .ok_or_else(|| ExecutionError::function_error("code_version", "missing version"))
}

fn cel_base_amount(This(field_val): This<Value>, expected_currency: Value) -> FnResult {
    let Value::String(cur) = expected_currency else {
        return Err(type_error("base_amount"));
    };
    if map_str(&field_val, "type") != Some("multi_currency") {
        return Err(ExecutionError::function_error(
            "base_amount",
            "expected multi_currency object",
        ));
    }
    let base_currency = map_str(&field_val, "base_currency")
        .ok_or_else(|| ExecutionError::function_error("base_amount", "missing base_currency"))?;
    if !base_currency.eq_ignore_ascii_case(cur.as_str()) {
        return Err(ExecutionError::function_error("base_amount", "currency_mismatch"));
    }
    let base_dec = map_str(&field_val, "base_decimal")
        .ok_or_else(|| ExecutionError::function_error("base_amount", "missing base_decimal"))?;
    let d = crate::checked_decimal(base_dec).map_err(|e| ExecutionError::function_error("base_amount", e))?;
    Ok(Value::from(d.normalize().to_string()))
}

fn cel_range_bound(field_val: &Value, fn_name: &str, primary_key: &str, fallback_key: &str) -> FnResult {
    if map_str(field_val, "type") != Some("numeric_range") {
        return Err(ExecutionError::function_error(fn_name, "expected numeric_range object"));
    }
    let Some(raw) = map_str(field_val, primary_key).or_else(|| map_str(field_val, fallback_key)) else {
        return Ok(Value::Null);
    };
    let d = crate::checked_decimal(raw).map_err(|e| ExecutionError::function_error(fn_name, e))?;
    Ok(Value::from(d.normalize().to_string()))
}

fn cel_range_min(This(field_val): This<Value>) -> FnResult {
    cel_range_bound(&field_val, "range_min", "min_base_decimal", "min_decimal")
}

fn cel_range_max(This(field_val): This<Value>) -> FnResult {
    cel_range_bound(&field_val, "range_max", "max_base_decimal", "max_decimal")
}

fn cel_tree_has(This(field_val): This<Value>, node_id: Value) -> FnResult {
    let Value::String(target) = node_id else {
        return Err(type_error("tree_has"));
    };
    if map_str(&field_val, "type") != Some("tree_select") {
        return Err(ExecutionError::function_error(
            "tree_has",
            "expected tree_select object",
        ));
    }
    let Value::Map(m) = &field_val else {
        return Err(type_error("tree_has"));
    };
    let ids_key = Key::String(Arc::new("ids".to_owned()));
    if let Some(Value::List(ids)) = m.map.get(&ids_key)
        && ids
            .iter()
            .any(|v| matches!(v, Value::String(s) if s.as_str() == target.as_str()))
    {
        return Ok(Value::Bool(true));
    }
    let paths_key = Key::String(Arc::new("paths".to_owned()));
    if let Some(Value::List(paths)) = m.map.get(&paths_key) {
        for path in paths.iter() {
            if let Value::List(nodes) = path
                && nodes
                    .iter()
                    .any(|v| matches!(v, Value::String(s) if s.as_str() == target.as_str()))
            {
                return Ok(Value::Bool(true));
            }
        }
    }
    Ok(Value::Bool(false))
}

fn cel_resource_id(This(field_val): This<Value>) -> FnResult {
    if map_str(&field_val, "type") != Some("resource") {
        return Err(ExecutionError::function_error(
            "resource_id",
            "expected resource object",
        ));
    }
    map_str(&field_val, "resource_id")
        .map(Value::from)
        .ok_or_else(|| ExecutionError::function_error("resource_id", "missing resource_id"))
}

fn cel_external_id(This(field_val): This<Value>) -> FnResult {
    if map_str(&field_val, "type") != Some("external_reference") {
        return Err(ExecutionError::function_error(
            "external_id",
            "expected external_reference object",
        ));
    }
    map_str(&field_val, "external_id")
        .map(Value::from)
        .ok_or_else(|| ExecutionError::function_error("external_id", "missing external_id"))
}

/// Registers every subset function. `patterns` holds the `matches` literals compiled at
/// [`crate::compile`] time.
pub fn register(ctx: &mut Context<'_>, patterns: Arc<Vec<(String, Regex)>>) {
    ctx.add_function("size", size);
    ctx.add_function("int", int);
    ctx.add_function("double", double);
    ctx.add_function("string", string);
    ctx.add_function("contains", contains);
    ctx.add_function("startsWith", starts_with);
    ctx.add_function("endsWith", ends_with);
    ctx.add_function("lower", lower);
    ctx.add_function("upper", upper);
    ctx.add_function("trim", trim);
    ctx.add_function("is_empty", is_empty);
    ctx.add_function("decimal_cmp", decimal_cmp);
    for name in [
        "decimal_add",
        "decimal_sub",
        "decimal_mul",
        "decimal_div",
        "decimal_round",
    ] {
        ctx.add_function(name, move |This(a): This<Value>, b: Value| -> FnResult {
            let operand = |v: &Value| {
                crate::checked_decimal(&one_string(name, v)?).map_err(|e| ExecutionError::function_error(name, e))
            };
            let left = operand(&a)?;
            let value = if name == "decimal_round" {
                let Value::Int(scale @ 0..=28) = b else {
                    return Err(type_error(name));
                };
                left.round_dp(u32::try_from(scale).map_err(|_| type_error(name))?)
            } else {
                let right = operand(&b)?;
                match name {
                    "decimal_add" => left.checked_add(right),
                    "decimal_sub" => left.checked_sub(right),
                    "decimal_mul" => left.checked_mul(right),
                    "decimal_div" if !right.is_zero() => left.checked_div(right),
                    _ => return Err(type_error(name)),
                }
                .ok_or_else(|| ExecutionError::function_error(name, "decimal_overflow"))?
            };
            Ok(Value::from(value.normalize().to_string()))
        });
    }
    ctx.add_function("date", date);
    ctx.add_function("days_between", days_between);
    ctx.add_function("qty", cel_qty);
    ctx.add_function("elapsed_ms", cel_elapsed_ms);
    ctx.add_function("ratio", cel_ratio);
    ctx.add_function("code_of", cel_code_of);
    ctx.add_function("code_system", cel_code_system);
    ctx.add_function("code_version", cel_code_version);
    ctx.add_function("base_amount", cel_base_amount);
    ctx.add_function("range_min", cel_range_min);
    ctx.add_function("range_max", cel_range_max);
    ctx.add_function("tree_has", cel_tree_has);
    ctx.add_function("resource_id", cel_resource_id);
    ctx.add_function("external_id", cel_external_id);
    ctx.add_function("getFullYear", get_full_year);
    ctx.add_function("getMonth", get_month);
    ctx.add_function("getDate", get_date);
    ctx.add_function("getDayOfWeek", get_day_of_week);
    ctx.add_function("getHours", get_hours);
    ctx.add_function("matches", move |This(this): This<Value>, pattern: Value| -> FnResult {
        let (subject, pattern) = string_pair("matches", &this, &pattern)?;
        let re = patterns
            .iter()
            .find(|(p, _)| p == pattern)
            .map(|(_, re)| re)
            .ok_or_else(|| type_error("matches"))?;
        Ok(Value::Bool(re.is_match(&utf16_view(subject))))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_print_like_ecmascript() {
        assert_eq!(format_double(1.5), "1.5");
        assert_eq!(format_double(1.0), "1");
        assert_eq!(format_double(-0.0), "0");
        assert_eq!(format_double(1e21), "1e+21");
        assert_eq!(format_double(1e20), "100000000000000000000");
        assert_eq!(format_double(1.5e-7), "1.5e-7");
        assert_eq!(format_double(0.000_001), "0.000001");
        assert_eq!(format_double(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(format_double(-123.456), "-123.456");
    }

    #[test]
    fn int_parsing_follows_bigint() {
        assert_eq!(int_from_string(""), Some(0));
        assert_eq!(int_from_string("-42"), Some(-42));
        assert_eq!(int_from_string("0b101"), Some(5));
        assert_eq!(int_from_string("0X1f"), Some(31));
        assert_eq!(int_from_string("0x1f"), None);
        assert_eq!(int_from_string(" 1"), None);
        assert_eq!(int_from_string("1.5"), None);
        assert_eq!(int_from_string("9223372036854775808"), None);
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("1970-01-02"), Some(86_400));
        assert_eq!(parse_date("2026-02-30"), None);
        assert_eq!(parse_date("0000-01-01"), None);
    }

    #[test]
    fn typed_v2_cel_accessors_and_negative_controls() {
        use crate::{Env, Vars, compile};
        use serde_json::json;

        let vars = Vars::new().with(
            "record",
            json!({
                "mass": {"type": "quantity", "v": 1, "decimal": "1250", "unit": "g", "base_decimal": "1250.000000", "base_unit": "g", "unit_set": "mass@1"},
                "slot": {"type": "datetime_range", "v": 1, "elapsed_ms": "3600000"},
                "dur": {"type": "duration", "v": 1, "ms": "900000"},
                "yield_ratio": {"type": "percentage", "v": 1, "ratio": "0.125000"},
                "fault": {"type": "coded_value", "v": 1, "system": "fault", "version": "2026.1", "code": "F01", "display": "Overheat"},
                "expense": {"type": "multi_currency", "v": 1, "decimal": "10.01", "currency": "USD", "base_currency": "GEL", "base_decimal": "27.03"},
                "dept": {"type": "tree_select", "v": 1, "tree": "org", "version": "r7", "ids": ["d2"], "paths": [["root", "d1", "d2"]]},
                "room": {"type": "resource", "v": 1, "pool": "rooms", "resource_id": "r101"},
                "ticket": {"type": "external_reference", "v": 1, "connection": "erp", "kind": "ticket", "external_id": "00017"},
                "spec": {"type": "numeric_range", "v": 1, "min_base_decimal": "5.000", "max_base_decimal": "10.000"}
            }),
        );

        let eval_bool = |expr: &str| {
            compile(expr, Env::FieldRule)
                .expect("compile")
                .eval_bool(&vars)
                .expect("eval")
        };

        assert!(eval_bool("decimal_cmp(qty(record.mass, 'kg'), '1.25') == 0"));
        assert!(eval_bool("elapsed_ms(record.slot) == 3600000"));
        assert!(eval_bool("elapsed_ms(record.dur) == 900000"));
        assert!(eval_bool("decimal_cmp(ratio(record.yield_ratio), '0.125') == 0"));
        assert!(eval_bool(
            "code_of(record.fault) == 'F01' && code_system(record.fault) == 'fault'"
        ));
        assert!(eval_bool(
            "decimal_cmp(base_amount(record.expense, 'GEL'), '27.03') == 0"
        ));
        assert!(eval_bool(
            "tree_has(record.dept, 'd1') && tree_has(record.dept, 'd2') && !tree_has(record.dept, 'd9')"
        ));
        assert!(eval_bool(
            "resource_id(record.room) == 'r101' && external_id(record.ticket) == '00017'"
        ));
        assert!(eval_bool(
            "decimal_cmp(range_min(record.spec), '5') == 0 && decimal_cmp(range_max(record.spec), '10') == 0"
        ));

        // Negative controls: dimension mismatch, currency mismatch, and implicit numeric extraction fail cleanly!
        assert!(
            compile("qty(record.mass, 'L') == '1'", Env::FieldRule)
                .unwrap()
                .eval_bool(&vars)
                .is_err()
        );
        assert!(
            compile("base_amount(record.expense, 'USD') == '27.03'", Env::FieldRule)
                .unwrap()
                .eval_bool(&vars)
                .is_err()
        );
        assert!(
            compile("record.mass > 1", Env::FieldRule)
                .unwrap()
                .eval_bool(&vars)
                .is_err()
        );
    }
}
