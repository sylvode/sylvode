//! Measurement and exact decimal/range field types:
//! - F01 `quantity`
//! - F06 `numeric_range`
//! - F07 `percentage`

use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::{Map, Value, json};
use sv_rules::RuleKind;

use super::{
    CelType, DefError, FieldType, Outlet, OutletRule, StorageKind, TypeError, TypeSettings,
    catalog_ctx::FieldDependencyResolver,
};
use crate::forms::schema::{FormField, NumericRangeFieldConfig, PercentageFieldConfig, QuantityFieldConfig};

const V2_RULES: &[RuleKind] = &[RuleKind::Cel, RuleKind::Plugin];

/// Parsed strict decimal string (no exponents, no commas, no `%`, max 28 sig digits, max 12 frac
/// digits, `-0` normalized to `0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrictDecimal {
    /// Raw canonical input string (negative zero normalized).
    pub canonical_input: String,
    /// Exact integer mantissa (`value = mantissa / 10^frac_digits`).
    pub mantissa: i128,
    /// Number of fractional digits in `mantissa`.
    pub frac_digits: u32,
}

/// Parses a JSON value requiring a strict decimal string (rejecting JSON numbers with
/// `TypeError::DecimalStringRequired` and malformed strings with `TypeError::DecimalInvalid`).
pub fn parse_strict_decimal_value(raw: &Value) -> Result<StrictDecimal, TypeError> {
    if raw.is_number() {
        return Err(TypeError::DecimalStringRequired);
    }
    let text = raw.as_str().ok_or(TypeError::DecimalInvalid)?;
    parse_strict_decimal_str(text)
}

/// Parses a strict decimal string without exponent, commas, whitespace padding, or `%`.
pub fn parse_strict_decimal_str(raw: &str) -> Result<StrictDecimal, TypeError> {
    if raw.is_empty() || raw.trim() != raw {
        return Err(TypeError::DecimalInvalid);
    }
    let (negative, unsigned) = if let Some(rest) = raw.strip_prefix('-') {
        (true, rest)
    } else if raw.starts_with('+') {
        return Err(TypeError::DecimalInvalid);
    } else {
        (false, raw)
    };
    if unsigned.is_empty() {
        return Err(TypeError::DecimalInvalid);
    }
    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => {
            if i.is_empty() || f.is_empty() || f.contains('.') {
                return Err(TypeError::DecimalInvalid);
            }
            (i, f)
        }
        None => (unsigned, ""),
    };
    if !int_part.bytes().all(|b| b.is_ascii_digit()) || !frac_part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TypeError::DecimalInvalid);
    }
    let frac_digits = u32::try_from(frac_part.len()).map_err(|_| TypeError::DecimalInvalid)?;
    if frac_digits > 12 {
        return Err(TypeError::PrecisionLoss);
    }
    let trimmed_int = int_part.trim_start_matches('0');
    let sig_digits = trimmed_int.len() + frac_part.len();
    if sig_digits > 28 {
        return Err(TypeError::DecimalInvalid);
    }
    let combined = format!("{int_part}{frac_part}");
    let mag = combined.parse::<i128>().map_err(|_| TypeError::DecimalInvalid)?;
    let is_zero = mag == 0;
    let mantissa = if negative && !is_zero {
        mag.checked_neg().ok_or(TypeError::DecimalInvalid)?
    } else {
        mag
    };
    let canonical_input = if is_zero {
        if frac_part.is_empty() {
            "0".to_string()
        } else {
            format!("0.{frac_part}")
        }
    } else if negative {
        format!("-{unsigned}")
    } else {
        unsigned.to_string()
    };
    Ok(StrictDecimal {
        canonical_input,
        mantissa,
        frac_digits,
    })
}

/// Converts a [`StrictDecimal`] by rational factor `(factor_num / factor_den)`.
///
/// Formats the result at exact `target_scale`, returning `TypeError::PrecisionLoss` if the result
/// cannot be represented exactly at `target_scale`.
pub fn convert_exact_to_scale(
    dec: &StrictDecimal,
    factor_num: i128,
    factor_den: i128,
    target_scale: u32,
) -> Result<String, TypeError> {
    if factor_den <= 0 || factor_num <= 0 || target_scale > 12 {
        return Err(TypeError::PrecisionLoss);
    }
    let scale_pow = pow10_i128(target_scale).ok_or(TypeError::PrecisionLoss)?;
    let in_pow = pow10_i128(dec.frac_digits).ok_or(TypeError::PrecisionLoss)?;

    // Exact numerator & denominator for `scaled_int = value * factor * 10^target_scale`.
    let numerator = dec
        .mantissa
        .checked_mul(factor_num)
        .and_then(|v| v.checked_mul(scale_pow))
        .ok_or(TypeError::PrecisionLoss)?;
    let denominator = in_pow.checked_mul(factor_den).ok_or(TypeError::PrecisionLoss)?;
    if numerator % denominator != 0 {
        return Err(TypeError::PrecisionLoss);
    }
    let scaled = numerator / denominator;
    Ok(format_scaled_i128(scaled, target_scale))
}

const fn pow10_i128(exp: u32) -> Option<i128> {
    10_i128.checked_pow(exp)
}

/// Formats `scaled / 10^scale` with exact `scale` fractional digits and no `-0`.
#[must_use]
pub fn format_scaled_i128(scaled: i128, scale: u32) -> String {
    if scaled == 0 {
        return if scale == 0 {
            "0".to_string()
        } else {
            format!("0.{}", "0".repeat(scale as usize))
        };
    }
    let neg = scaled < 0;
    let abs = scaled.unsigned_abs();
    let sign = if neg { "-" } else { "" };
    if scale == 0 {
        return format!("{sign}{abs}");
    }
    let divisor = 10_u128.pow(scale);
    let whole = abs / divisor;
    let frac = abs % divisor;
    format!("{sign}{whole}.{frac:0width$}", width = scale as usize)
}

fn parse_config_object<'a>(raw: &'a Map<String, Value>, key: &str) -> Result<&'a Map<String, Value>, DefError> {
    let path = format!("/{key}");
    let obj = raw.get(key).and_then(Value::as_object).ok_or_else(|| {
        DefError::new(
            &path,
            "field_config_invalid",
            format!("{key} config object is required"),
        )
    })?;
    let v = obj.get("v").and_then(Value::as_u64);
    if v != Some(1) {
        return Err(DefError::new(
            format!("{path}/v"),
            "field_config_invalid",
            format!("{key}.v must be 1"),
        ));
    }
    Ok(obj)
}

fn check_allowed_config_keys(obj: &Map<String, Value>, prefix: &str, allowed: &[&str]) -> Result<(), DefError> {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(DefError::new(
                format!("/{prefix}/{k}"),
                "field_config_invalid",
                format!("unknown {prefix} config key: {k}"),
            ));
        }
    }
    Ok(())
}

fn required_nonempty_str(obj: &Map<String, Value>, prefix: &str, key: &str) -> Result<String, DefError> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            DefError::new(
                format!("/{prefix}/{key}"),
                "field_config_invalid",
                format!("{prefix}.{key} must be a non-empty string"),
            )
        })
}

fn required_string_list(obj: &Map<String, Value>, prefix: &str, key: &str) -> Result<Vec<String>, DefError> {
    let arr = obj.get(key).and_then(Value::as_array).ok_or_else(|| {
        DefError::new(
            format!("/{prefix}/{key}"),
            "field_config_invalid",
            format!("{prefix}.{key} must be a non-empty array of strings"),
        )
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().map(str::trim).filter(|v| !v.is_empty()).ok_or_else(|| {
            DefError::new(
                format!("/{prefix}/{key}"),
                "field_config_invalid",
                format!("{prefix}.{key} items must be non-empty strings"),
            )
        })?;
        if !out.iter().any(|existing| existing == s) {
            out.push(s.to_string());
        }
    }
    if out.is_empty() {
        return Err(DefError::new(
            format!("/{prefix}/{key}"),
            "field_config_invalid",
            format!("{prefix}.{key} must not be empty"),
        ));
    }
    Ok(out)
}

fn parse_scale(obj: &Map<String, Value>, prefix: &str, key: &str, default_val: u32) -> Result<u32, DefError> {
    let Some(raw) = obj.get(key) else {
        return Ok(default_val);
    };
    let val = raw.as_u64().ok_or_else(|| {
        DefError::new(
            format!("/{prefix}/{key}"),
            "field_config_invalid",
            format!("{prefix}.{key} must be an integer 0..=12"),
        )
    })?;
    if val > 12 {
        return Err(DefError::new(
            format!("/{prefix}/{key}"),
            "field_config_invalid",
            format!("{prefix}.{key} must be <= 12"),
        ));
    }
    u32::try_from(val).map_err(|_| {
        DefError::new(
            format!("/{prefix}/{key}"),
            "field_config_invalid",
            format!("{prefix}.{key} out of range"),
        )
    })
}

const fn v2_numeric_outlet(outlet: Outlet) -> OutletRule {
    match outlet {
        Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
        Outlet::SiteRead | Outlet::SiteSubmit => OutletRule::Reject,
        _ => OutletRule::Value,
    }
}

// ----- F01 quantity ---------------------------------------------------------------------------

/// `quantity`: decimal measurement with versioned unit conversion.
pub struct Quantity;

impl Quantity {
    /// Normalizes a `quantity` input against a tenant-scoped dependency resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.quantity.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "decimal" | "unit" => {}
                "type" | "v" | "base_decimal" | "base_unit" | "unit_set" => {
                    return Err(TypeError::ServerFieldForbidden);
                }
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let raw_dec = obj.get("decimal").ok_or(TypeError::DecimalInvalid)?;
        let dec = parse_strict_decimal_value(raw_dec)?;
        if !cfg.allow_negative && dec.mantissa < 0 {
            return Err(TypeError::DecimalInvalid);
        }
        let unit = obj
            .get("unit")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::UnitDimensionMismatch)?;
        if !cfg.units.iter().any(|u| u == unit) {
            return Err(TypeError::UnitDimensionMismatch);
        }
        let unit_set = resolver
            .resolve_unit_set(&cfg.unit_set)
            .ok_or(TypeError::ReferenceUnavailable)?;
        if unit_set.dimension != cfg.dimension || unit_set.base_unit != cfg.base_unit {
            return Err(TypeError::UnitDimensionMismatch);
        }
        let &(num, den) = unit_set.factors.get(unit).ok_or(TypeError::UnitDimensionMismatch)?;
        let base_decimal = convert_exact_to_scale(&dec, num, den, cfg.scale)?;
        Ok(json!({
            "type": "quantity",
            "v": 1,
            "decimal": dec.canonical_input,
            "unit": unit,
            "base_decimal": base_decimal,
            "base_unit": cfg.base_unit,
            "unit_set": cfg.unit_set,
        }))
    }
}

impl FieldType for Quantity {
    fn name(&self) -> &'static str {
        "quantity"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::String)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_object(raw, "quantity")?;
        check_allowed_config_keys(
            obj,
            "quantity",
            &[
                "v",
                "dimension",
                "units",
                "base_unit",
                "unit_set",
                "scale",
                "allow_negative",
            ],
        )?;
        let dimension = required_nonempty_str(obj, "quantity", "dimension")?;
        let units = required_string_list(obj, "quantity", "units")?;
        let base_unit = required_nonempty_str(obj, "quantity", "base_unit")?;
        let unit_set = required_nonempty_str(obj, "quantity", "unit_set")?;
        let scale = parse_scale(obj, "quantity", "scale", 6)?;
        let allow_negative = obj.get("allow_negative").and_then(Value::as_bool).unwrap_or(false);
        Ok(TypeSettings::Quantity(QuantityFieldConfig {
            dimension,
            units,
            base_unit,
            unit_set,
            scale,
            allow_negative,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_with_resolver(field, raw, &super::catalog_ctx::BuiltinOnlyResolver)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        v2_numeric_outlet(outlet)
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("base_decimal").cloned()
    }
}

// ----- F06 numeric_range ----------------------------------------------------------------------

/// `numeric_range`: lower/upper decimal endpoints with explicit inclusivity and optional unit.
pub struct NumericRange;

impl NumericRange {
    /// Normalizes a `numeric_range` input against a tenant-scoped dependency resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.numeric_range.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "lower" | "upper" | "lower_inc" | "upper_inc" | "unit" => {}
                "type" | "v" | "base_lower" | "base_upper" | "base_unit" | "unit_set" => {
                    return Err(TypeError::ServerFieldForbidden);
                }
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let lower_inc = obj
            .get("lower_inc")
            .and_then(Value::as_bool)
            .ok_or(TypeError::Mismatch)?;
        let upper_inc = obj
            .get("upper_inc")
            .and_then(Value::as_bool)
            .ok_or(TypeError::Mismatch)?;
        let raw_lower = obj.get("lower").unwrap_or(&Value::Null);
        let raw_upper = obj.get("upper").unwrap_or(&Value::Null);

        let lower = if raw_lower.is_null() {
            None
        } else {
            Some(parse_strict_decimal_value(raw_lower)?)
        };
        let upper = if raw_upper.is_null() {
            None
        } else {
            Some(parse_strict_decimal_value(raw_upper)?)
        };

        // At least one bound must be present; unbounded side must be open (`*_inc == false`).
        if lower.is_none() && upper.is_none() {
            return Err(TypeError::RangeUnbounded);
        }
        if (lower.is_none() || upper.is_none()) && !cfg.allow_unbounded {
            return Err(TypeError::RangeUnbounded);
        }
        if lower.is_none() && lower_inc {
            return Err(TypeError::RangeUnbounded);
        }
        if upper.is_none() && upper_inc {
            return Err(TypeError::RangeUnbounded);
        }

        let unit = obj
            .get("unit")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::UnitDimensionMismatch)?;
        if cfg.dimension == "scalar" && unit != "1" {
            return Err(TypeError::UnitDimensionMismatch);
        }
        if !cfg.units.iter().any(|u| u == unit) {
            return Err(TypeError::UnitDimensionMismatch);
        }
        let unit_set = resolver
            .resolve_unit_set(&cfg.unit_set)
            .ok_or(TypeError::ReferenceUnavailable)?;
        if unit_set.dimension != cfg.dimension || unit_set.base_unit != cfg.base_unit {
            return Err(TypeError::UnitDimensionMismatch);
        }
        let &(num, den) = unit_set.factors.get(unit).ok_or(TypeError::UnitDimensionMismatch)?;

        let base_lower = match &lower {
            Some(l) => Some(convert_exact_to_scale(l, num, den, cfg.scale)?),
            None => None,
        };
        let base_upper = match &upper {
            Some(u) => Some(convert_exact_to_scale(u, num, den, cfg.scale)?),
            None => None,
        };

        if let (Some(bl), Some(bu)) = (&base_lower, &base_upper) {
            let dl = Decimal::from_str(bl).map_err(|_| TypeError::DecimalInvalid)?;
            let du = Decimal::from_str(bu).map_err(|_| TypeError::DecimalInvalid)?;
            if dl > du || (dl == du && !(lower_inc && upper_inc)) {
                return Err(TypeError::RangeEmpty);
            }
        }

        Ok(json!({
            "type": "numeric_range",
            "v": 1,
            "lower": lower.as_ref().map(|d| d.canonical_input.as_str()),
            "upper": upper.as_ref().map(|d| d.canonical_input.as_str()),
            "lower_inc": lower_inc,
            "upper_inc": upper_inc,
            "unit": unit,
            "base_lower": base_lower,
            "base_upper": base_upper,
            "base_unit": cfg.base_unit,
            "unit_set": cfg.unit_set,
        }))
    }
}

impl FieldType for NumericRange {
    fn name(&self) -> &'static str {
        "numeric_range"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::String)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_object(raw, "numeric_range")?;
        check_allowed_config_keys(
            obj,
            "numeric_range",
            &[
                "v",
                "dimension",
                "base_unit",
                "unit_set",
                "units",
                "scale",
                "allow_unbounded",
            ],
        )?;
        let dimension = required_nonempty_str(obj, "numeric_range", "dimension")?;
        let base_unit = required_nonempty_str(obj, "numeric_range", "base_unit")?;
        let unit_set = required_nonempty_str(obj, "numeric_range", "unit_set")?;
        let units = required_string_list(obj, "numeric_range", "units")?;
        let scale = parse_scale(obj, "numeric_range", "scale", 6)?;
        let allow_unbounded = obj.get("allow_unbounded").and_then(Value::as_bool).unwrap_or(true);
        Ok(TypeSettings::NumericRange(NumericRangeFieldConfig {
            dimension,
            base_unit,
            unit_set,
            units,
            scale,
            allow_unbounded,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_with_resolver(field, raw, &super::catalog_ctx::BuiltinOnlyResolver)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        v2_numeric_outlet(outlet)
    }
}

// ----- F07 percentage -------------------------------------------------------------------------

/// `percentage`: exact ratio decimal string (`0.125` = `12.50%`), never implicitly guessing `%`.
pub struct Percentage;

impl Percentage {
    /// Normalizes a `percentage` input (`{"ratio": "0.125"}`).
    pub fn normalize_value(field: &FormField, raw: &Value) -> Result<Value, TypeError> {
        let cfg = field.percentage.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "ratio" => {}
                "type" | "v" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let raw_ratio = obj.get("ratio").ok_or(TypeError::DecimalInvalid)?;
        let dec = parse_strict_decimal_value(raw_ratio)?;
        let canonical = convert_exact_to_scale(&dec, 1, 1, cfg.scale)?;
        let val = Decimal::from_str(&canonical).map_err(|_| TypeError::DecimalInvalid)?;
        let min_r = Decimal::from_str(&cfg.min_ratio).map_err(|_| TypeError::FieldConfigInvalid)?;
        let max_r = Decimal::from_str(&cfg.max_ratio).map_err(|_| TypeError::FieldConfigInvalid)?;
        if val < min_r || val > max_r {
            return Err(TypeError::RatioBounds);
        }
        Ok(json!({
            "type": "percentage",
            "v": 1,
            "ratio": canonical,
        }))
    }
}

impl FieldType for Percentage {
    fn name(&self) -> &'static str {
        "percentage"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::String)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_object(raw, "percentage")?;
        check_allowed_config_keys(
            obj,
            "percentage",
            &["v", "min_ratio", "max_ratio", "scale", "display_decimals"],
        )?;
        let min_ratio = obj
            .get("min_ratio")
            .and_then(Value::as_str)
            .unwrap_or("0")
            .trim()
            .to_string();
        let max_ratio = obj
            .get("max_ratio")
            .and_then(Value::as_str)
            .unwrap_or("1")
            .trim()
            .to_string();
        let min_d = Decimal::from_str(&min_ratio).map_err(|_| {
            DefError::new(
                "/percentage/min_ratio",
                "field_config_invalid",
                "percentage.min_ratio must be a decimal string",
            )
        })?;
        let max_d = Decimal::from_str(&max_ratio).map_err(|_| {
            DefError::new(
                "/percentage/max_ratio",
                "field_config_invalid",
                "percentage.max_ratio must be a decimal string",
            )
        })?;
        if min_d > max_d {
            return Err(DefError::new(
                "/percentage",
                "field_config_invalid",
                "percentage.min_ratio must be <= max_ratio",
            ));
        }
        let scale = parse_scale(obj, "percentage", "scale", 6)?;
        let display_decimals = parse_scale(obj, "percentage", "display_decimals", 2)?;
        Ok(TypeSettings::Percentage(PercentageFieldConfig {
            min_ratio,
            max_ratio,
            scale,
            display_decimals,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_value(field, raw)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        v2_numeric_outlet(outlet)
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("ratio").cloned()
    }
}
