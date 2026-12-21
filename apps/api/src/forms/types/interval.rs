//! Calendar interval, zoned datetime interval, and elapsed duration field types:
//! - F02 `date_range`
//! - F03 `datetime_range`
//! - F04 `duration`

use serde_json::{Map, Value, json};
use sv_rules::RuleKind;
use time::{Date, Month};

use super::{CelType, DefError, FieldType, Outlet, OutletRule, StorageKind, TypeError, TypeSettings};
use crate::{
    enterprise::{
        timezone::validate_iana_timezone,
        tzif::{ZonedTimeError, validate_zoned_rfc3339},
    },
    forms::schema::{DateRangeFieldConfig, DateTimeRangeFieldConfig, DurationFieldConfig, FormField},
};

const V2_RULES: &[RuleKind] = &[RuleKind::Cel, RuleKind::Plugin];

const fn v2_temporal_outlet(outlet: Outlet) -> OutletRule {
    match outlet {
        Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
        Outlet::SiteRead | Outlet::SiteSubmit => OutletRule::Reject,
        _ => OutletRule::Value,
    }
}

fn parse_config_v1<'a>(
    raw: &'a Map<String, Value>,
    key: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, DefError> {
    let path = format!("/{key}");
    let obj = raw.get(key).and_then(Value::as_object).ok_or_else(|| {
        DefError::new(
            &path,
            "field_config_invalid",
            format!("{key} config object is required"),
        )
    })?;
    if obj.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(DefError::new(
            format!("{path}/v"),
            "field_config_invalid",
            format!("{key}.v must be 1"),
        ));
    }
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(DefError::new(
                format!("{path}/{k}"),
                "field_config_invalid",
                format!("unknown {key} config key: {k}"),
            ));
        }
    }
    Ok(obj)
}

fn parse_strict_iso_date(raw: &str) -> Result<Date, TypeError> {
    if raw.len() != 10 {
        return Err(TypeError::DateInvalid);
    }
    let bytes = raw.as_bytes();
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
        return Err(TypeError::DateInvalid);
    }
    let year: i32 = raw
        .get(0..4)
        .and_then(|s| s.parse().ok())
        .ok_or(TypeError::DateInvalid)?;
    let month_u8: u8 = raw
        .get(5..7)
        .and_then(|s| s.parse().ok())
        .ok_or(TypeError::DateInvalid)?;
    let day: u8 = raw
        .get(8..10)
        .and_then(|s| s.parse().ok())
        .ok_or(TypeError::DateInvalid)?;
    let month = Month::try_from(month_u8).map_err(|_| TypeError::DateInvalid)?;
    Date::from_calendar_date(year, month, day).map_err(|_| TypeError::DateInvalid)
}

// ----- F02 date_range -------------------------------------------------------------------------

/// `date_range`: calendar day interval `[start, end)` with exact day count.
pub struct DateRange;

impl DateRange {
    pub fn normalize_value(field: &FormField, raw: &Value) -> Result<Value, TypeError> {
        let cfg = field.date_range.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "start" | "end" => {}
                "type" | "v" | "days" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let start_str = obj.get("start").and_then(Value::as_str).ok_or(TypeError::DateInvalid)?;
        let end_str = obj.get("end").and_then(Value::as_str).ok_or(TypeError::DateInvalid)?;
        let start = parse_strict_iso_date(start_str)?;
        let end = parse_strict_iso_date(end_str)?;
        let days = (end - start).whole_days();
        if days <= 0 {
            return Err(TypeError::RangeOrder);
        }
        if let Some(max_days) = cfg.max_days
            && days > max_days
        {
            return Err(TypeError::RangeOrder);
        }
        Ok(json!({
            "type": "date_range",
            "v": 1,
            "start": start_str,
            "end": end_str,
            "days": days,
        }))
    }
}

impl FieldType for DateRange {
    fn name(&self) -> &'static str {
        "date_range"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::Int)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_v1(raw, "date_range", &["v", "bounds", "max_days", "zone"])?;
        let bounds = obj.get("bounds").and_then(Value::as_str).unwrap_or("[)").to_string();
        if bounds != "[)" {
            return Err(DefError::new(
                "/date_range/bounds",
                "field_config_invalid",
                "date_range.bounds must be \"[)\"",
            ));
        }
        let max_days = match obj.get("max_days") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let d = v.as_i64().filter(|&n| n > 0).ok_or_else(|| {
                    DefError::new(
                        "/date_range/max_days",
                        "field_config_invalid",
                        "date_range.max_days must be a positive integer",
                    )
                })?;
                Some(d)
            }
        };
        let zone = match obj.get("zone") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let z = v.as_str().ok_or_else(|| {
                    DefError::new(
                        "/date_range/zone",
                        "field_config_invalid",
                        "date_range.zone must be an IANA timezone string",
                    )
                })?;
                let validated = validate_iana_timezone(z).map_err(|_| {
                    DefError::new(
                        "/date_range/zone",
                        "field_config_invalid",
                        "date_range.zone must be a valid IANA timezone",
                    )
                })?;
                Some(validated)
            }
        };
        Ok(TypeSettings::DateRange(DateRangeFieldConfig { bounds, max_days, zone }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_value(field, raw)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        v2_temporal_outlet(outlet)
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("days").cloned()
    }
}

// ----- F03 datetime_range ---------------------------------------------------------------------

/// `datetime_range`: explicit-offset RFC 3339 interval verified against IANA `TZif` rules.
pub struct DateTimeRange;

impl DateTimeRange {
    pub fn normalize_value(field: &FormField, raw: &Value) -> Result<Value, TypeError> {
        let cfg = field.datetime_range.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "start" | "end" | "zone" => {}
                "type" | "v" | "start_utc" | "end_utc" | "elapsed_ms" => {
                    return Err(TypeError::ServerFieldForbidden);
                }
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let start_str = obj.get("start").and_then(Value::as_str).ok_or(TypeError::DateInvalid)?;
        let end_str = obj.get("end").and_then(Value::as_str).ok_or(TypeError::DateInvalid)?;
        let zone = obj
            .get("zone")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|z| !z.is_empty())
            .ok_or(TypeError::LocalTimeInvalid)?;
        if !cfg.zones.is_empty() && !cfg.zones.iter().any(|z| z == zone) {
            return Err(TypeError::LocalTimeInvalid);
        }
        let start = validate_zoned_rfc3339(start_str, zone).map_err(map_zoned_err)?;
        let end = validate_zoned_rfc3339(end_str, zone).map_err(map_zoned_err)?;
        let elapsed_ms = end.utc_ms.checked_sub(start.utc_ms).ok_or(TypeError::RangeOrder)?;
        if elapsed_ms <= 0 {
            return Err(TypeError::RangeOrder);
        }
        Ok(json!({
            "type": "datetime_range",
            "v": 1,
            "start": start_str,
            "end": end_str,
            "zone": zone,
            "start_utc": start.utc_rfc3339_ms,
            "end_utc": end.utc_rfc3339_ms,
            "elapsed_ms": elapsed_ms.to_string(),
        }))
    }
}

const fn map_zoned_err(err: ZonedTimeError) -> TypeError {
    match err {
        ZonedTimeError::OffsetRequired => TypeError::OffsetRequired,
        ZonedTimeError::LocalTimeInvalid | ZonedTimeError::ZoneInvalid => TypeError::LocalTimeInvalid,
        ZonedTimeError::Malformed => TypeError::DateInvalid,
    }
}

impl FieldType for DateTimeRange {
    fn name(&self) -> &'static str {
        "datetime_range"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::Int)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_v1(raw, "datetime_range", &["v", "bounds", "zones", "precision"])?;
        let bounds = obj.get("bounds").and_then(Value::as_str).unwrap_or("[)").to_string();
        if bounds != "[)" {
            return Err(DefError::new(
                "/datetime_range/bounds",
                "field_config_invalid",
                "datetime_range.bounds must be \"[)\"",
            ));
        }
        let precision = obj.get("precision").and_then(Value::as_str).unwrap_or("ms").to_string();
        if precision != "ms" {
            return Err(DefError::new(
                "/datetime_range/precision",
                "field_config_invalid",
                "datetime_range.precision must be \"ms\"",
            ));
        }
        let mut zones = Vec::new();
        if let Some(arr) = obj.get("zones").and_then(Value::as_array) {
            for item in arr {
                let raw_zone = item.as_str().ok_or_else(|| {
                    DefError::new(
                        "/datetime_range/zones",
                        "field_config_invalid",
                        "datetime_range.zones entries must be IANA strings",
                    )
                })?;
                let validated = validate_iana_timezone(raw_zone).map_err(|_| {
                    DefError::new(
                        "/datetime_range/zones",
                        "field_config_invalid",
                        "datetime_range.zones contains unsupported IANA timezone",
                    )
                })?;
                if !zones.iter().any(|z| z == &validated) {
                    zones.push(validated);
                }
            }
        }
        Ok(TypeSettings::DateTimeRange(DateTimeRangeFieldConfig {
            bounds,
            zones,
            precision,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_value(field, raw)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        v2_temporal_outlet(outlet)
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value
            .get("elapsed_ms")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok())
            .map(Value::from)
    }
}

// ----- F04 duration ---------------------------------------------------------------------------

/// `duration`: elapsed milliseconds stored as exact integer string (PG `BIGINT`).
pub struct Duration;

impl Duration {
    pub fn normalize_value(field: &FormField, raw: &Value) -> Result<Value, TypeError> {
        let cfg = field.duration.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "ms" => {}
                "type" | "v" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let ms_raw = obj.get("ms").ok_or(TypeError::DurationIntegerRequired)?;
        let ms_str = ms_raw.as_str().ok_or(TypeError::DurationIntegerRequired)?;
        if ms_str.is_empty() || ms_str.trim() != ms_str || ms_str.starts_with('+') {
            return Err(TypeError::DurationIntegerRequired);
        }
        let unsigned = ms_str.strip_prefix('-').unwrap_or(ms_str);
        if unsigned.is_empty() || !unsigned.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TypeError::DurationIntegerRequired);
        }
        let ms = ms_str.parse::<i64>().map_err(|_| TypeError::DurationBounds)?;
        if !cfg.allow_negative && ms < 0 {
            return Err(TypeError::DurationBounds);
        }
        if let Some(max_ms) = cfg.max_ms
            && ms.abs() > max_ms
        {
            return Err(TypeError::DurationBounds);
        }
        Ok(json!({
            "type": "duration",
            "v": 1,
            "ms": ms.to_string(),
        }))
    }
}

impl FieldType for Duration {
    fn name(&self) -> &'static str {
        "duration"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::Int)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_v1(raw, "duration", &["v", "allow_negative", "max_ms", "display_unit"])?;
        let allow_negative = obj.get("allow_negative").and_then(Value::as_bool).unwrap_or(false);
        let max_ms = match obj.get("max_ms") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let parsed = v
                    .as_str()
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|&n| n >= 0)
                    .ok_or_else(|| {
                        DefError::new(
                            "/duration/max_ms",
                            "field_config_invalid",
                            "duration.max_ms must be a non-negative integer string",
                        )
                    })?;
                Some(parsed)
            }
        };
        let display_unit = obj
            .get("display_unit")
            .and_then(Value::as_str)
            .unwrap_or("min")
            .to_string();
        if !matches!(display_unit.as_str(), "ms" | "s" | "min" | "h") {
            return Err(DefError::new(
                "/duration/display_unit",
                "field_config_invalid",
                "duration.display_unit must be ms, s, min, or h",
            ));
        }
        Ok(TypeSettings::Duration(DurationFieldConfig {
            allow_negative,
            max_ms,
            display_unit,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_value(field, raw)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        v2_temporal_outlet(outlet)
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value
            .get("ms")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok())
            .map(Value::from)
    }
}
