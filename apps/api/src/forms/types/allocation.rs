//! Multi-currency frozen FX snapshots and allocatable resource references:
//! - F08 `multi_currency`
//! - F10 `resource`

use std::str::FromStr;

use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Map, Value, json};
use sv_rules::RuleKind;

use super::{
    CelType, DefError, FieldType, Outlet, OutletRule, StorageKind, TypeError, TypeSettings,
    catalog_ctx::{FieldDependencyResolver, QuoteSnapshot, ResourceLookup},
    measurement::parse_strict_decimal_value,
};
use crate::{
    enterprise::currency::{minor_unit_precision, normalize_currency_code},
    forms::schema::{FormField, MultiCurrencyFieldConfig, ResourceFieldConfig},
};

const V2_RULES: &[RuleKind] = &[RuleKind::Cel, RuleKind::Plugin];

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

fn format_decimal_fixed(value: Decimal, scale: u32) -> String {
    let rounded = value.round_dp_with_strategy(scale, RoundingStrategy::MidpointAwayFromZero);
    let normalized = if rounded.is_zero() { Decimal::ZERO } else { rounded };
    format!("{normalized:.prec$}", prec = scale as usize)
}

// ----- F08 multi_currency ---------------------------------------------------------------------

/// `multi_currency`: original currency decimal with server-frozen immutable FX snapshot.
pub struct MultiCurrency;

impl MultiCurrency {
    /// Normalizes a `multi_currency` input against a tenant-scoped immutable quote resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.multi_currency.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "decimal" | "currency" | "posted_at" | "quote_id" => {}
                "type" | "v" | "base_currency" | "base_decimal" | "rate" | "direction" | "source" | "effective_at"
                | "rounding" => {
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
        let currency = obj
            .get("currency")
            .and_then(Value::as_str)
            .map(|c| c.trim().to_ascii_uppercase())
            .filter(|c| !c.is_empty())
            .ok_or(TypeError::Mismatch)?;
        if !cfg.currencies.iter().any(|c| c == &currency) {
            return Err(TypeError::Mismatch);
        }
        let orig_scale = minor_unit_precision(&currency).map_err(|_| TypeError::Mismatch)?;
        if dec.frac_digits > orig_scale {
            return Err(TypeError::PrecisionLoss);
        }
        let orig_val = Decimal::from_str(&dec.canonical_input).map_err(|_| TypeError::DecimalInvalid)?;
        let canonical_orig = format_decimal_fixed(orig_val, orig_scale);

        let posted_at = obj
            .get("posted_at")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::DateInvalid)?;
        // Must be valid RFC 3339 timestamp with explicit offset.
        time::OffsetDateTime::parse(posted_at, &time::format_description::well_known::Rfc3339)
            .map_err(|_| TypeError::DateInvalid)?;

        let quote_id = obj
            .get("quote_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let base_scale = minor_unit_precision(&cfg.base_currency).map_err(|_| TypeError::FieldConfigInvalid)?;

        let snapshot = if currency == cfg.base_currency {
            QuoteSnapshot {
                id: quote_id.unwrap_or("identity").to_string(),
                source: "identity".to_string(),
                from_currency: currency.clone(),
                to_currency: cfg.base_currency.clone(),
                rate: "1.000000000000".to_string(),
                direction: format!("{currency}/{}", cfg.base_currency),
                effective_at: posted_at.to_string(),
            }
        } else {
            resolver
                .resolve_quote(quote_id, &currency, &cfg.base_currency, posted_at)
                .ok_or(TypeError::QuoteUnavailable)?
        };

        let rate_dec = Decimal::from_str(&snapshot.rate).map_err(|_| TypeError::QuoteUnavailable)?;
        if rate_dec <= Decimal::ZERO {
            return Err(TypeError::QuoteUnavailable);
        }
        let converted = orig_val.checked_mul(rate_dec).ok_or(TypeError::PrecisionLoss)?;
        let base_decimal = format_decimal_fixed(converted, base_scale);
        let rate_str = format_decimal_fixed(rate_dec, 12);

        Ok(json!({
            "type": "multi_currency",
            "v": 1,
            "decimal": canonical_orig,
            "currency": currency,
            "posted_at": posted_at,
            "quote_id": snapshot.id,
            "base_currency": cfg.base_currency,
            "base_decimal": base_decimal,
            "rate": rate_str,
            "direction": snapshot.direction,
            "source": snapshot.source,
            "effective_at": snapshot.effective_at,
            "rounding": "half_up",
        }))
    }
}

impl FieldType for MultiCurrency {
    fn name(&self) -> &'static str {
        "multi_currency"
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
        let obj = parse_config_v1(
            raw,
            "multi_currency",
            &["v", "currencies", "base_currency", "rate_policy", "allow_negative"],
        )?;
        let base_raw = obj.get("base_currency").and_then(Value::as_str).ok_or_else(|| {
            DefError::new(
                "/multi_currency/base_currency",
                "field_config_invalid",
                "multi_currency.base_currency is required",
            )
        })?;
        let base_currency = normalize_currency_code(base_raw).map_err(|_| {
            DefError::new(
                "/multi_currency/base_currency",
                "field_config_invalid",
                "unsupported ISO-4217 base_currency",
            )
        })?;
        let raw_list = obj.get("currencies").and_then(Value::as_array).ok_or_else(|| {
            DefError::new(
                "/multi_currency/currencies",
                "field_config_invalid",
                "multi_currency.currencies must be a non-empty array",
            )
        })?;
        let mut currencies = Vec::with_capacity(raw_list.len());
        for item in raw_list {
            let code_raw = item.as_str().ok_or_else(|| {
                DefError::new(
                    "/multi_currency/currencies",
                    "field_config_invalid",
                    "multi_currency.currencies items must be ISO-4217 strings",
                )
            })?;
            let code = normalize_currency_code(code_raw).map_err(|_| {
                DefError::new(
                    "/multi_currency/currencies",
                    "field_config_invalid",
                    "unsupported ISO-4217 currency in multi_currency.currencies",
                )
            })?;
            if !currencies.iter().any(|c| c == &code) {
                currencies.push(code);
            }
        }
        if currencies.is_empty() {
            return Err(DefError::new(
                "/multi_currency/currencies",
                "field_config_invalid",
                "multi_currency.currencies must not be empty",
            ));
        }
        let rate_policy = obj
            .get("rate_policy")
            .and_then(Value::as_str)
            .unwrap_or("posted_at")
            .to_string();
        if !matches!(rate_policy.as_str(), "posted_at" | "quote_id") {
            return Err(DefError::new(
                "/multi_currency/rate_policy",
                "field_config_invalid",
                "multi_currency.rate_policy must be posted_at or quote_id",
            ));
        }
        let allow_negative = obj.get("allow_negative").and_then(Value::as_bool).unwrap_or(false);
        Ok(TypeSettings::MultiCurrency(MultiCurrencyFieldConfig {
            currencies,
            base_currency,
            rate_policy,
            allow_negative,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_with_resolver(field, raw, &super::catalog_ctx::BuiltinOnlyResolver)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        match outlet {
            Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
            Outlet::SiteRead | Outlet::SiteSubmit => OutletRule::Reject,
            _ => OutletRule::Value,
        }
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("base_decimal").cloned()
    }
}

// ----- F10 resource ---------------------------------------------------------------------------

/// `resource`: reference to a managed schedulable resource pool entry.
pub struct Resource;

impl Resource {
    /// Normalizes a `resource` input against a tenant-scoped resource pool resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        prior: Option<&Value>,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.resource.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "pool" | "resource_id" => {}
                "type" | "v" | "kind" | "label" | "revision" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let pool = obj
            .get("pool")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::ReferenceUnavailable)?;
        let resource_id = obj
            .get("resource_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::ReferenceUnavailable)?;
        if pool != cfg.pool {
            return Err(TypeError::ReferenceUnavailable);
        }

        let same_as_prior = prior.and_then(Value::as_object).is_some_and(|p| {
            p.get("pool").and_then(Value::as_str) == Some(pool)
                && p.get("resource_id").and_then(Value::as_str) == Some(resource_id)
        });

        let (kind, label, revision) = match resolver.resolve_resource(pool, resource_id) {
            ResourceLookup::Active { kind, label, revision } => (kind, label, revision),
            ResourceLookup::Inactive { kind, label, revision } => {
                if same_as_prior {
                    (kind, label, revision)
                } else {
                    return Err(TypeError::ResourceInactive);
                }
            }
            ResourceLookup::Unavailable => return Err(TypeError::ReferenceUnavailable),
        };

        if !cfg.kinds.iter().any(|k| k == &kind) {
            return Err(TypeError::ReferenceUnavailable);
        }

        Ok(json!({
            "type": "resource",
            "v": 1,
            "pool": pool,
            "resource_id": resource_id,
            "kind": kind,
            "label": label,
            "revision": revision,
        }))
    }
}

impl FieldType for Resource {
    fn name(&self) -> &'static str {
        "resource"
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
        let obj = parse_config_v1(raw, "resource", &["v", "pool", "kinds", "booking"])?;
        let pool = obj
            .get("pool")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                DefError::new(
                    "/resource/pool",
                    "field_config_invalid",
                    "resource.pool must be a non-empty string",
                )
            })?
            .to_string();
        let kinds_arr = obj.get("kinds").and_then(Value::as_array).ok_or_else(|| {
            DefError::new(
                "/resource/kinds",
                "field_config_invalid",
                "resource.kinds must be a non-empty array",
            )
        })?;
        let mut kinds = Vec::with_capacity(kinds_arr.len());
        for item in kinds_arr {
            let k = item.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                DefError::new(
                    "/resource/kinds",
                    "field_config_invalid",
                    "resource.kinds entries must be non-empty strings",
                )
            })?;
            if !kinds.iter().any(|e| e == k) {
                kinds.push(k.to_string());
            }
        }
        if kinds.is_empty() {
            return Err(DefError::new(
                "/resource/kinds",
                "field_config_invalid",
                "resource.kinds must not be empty",
            ));
        }
        let booking = obj
            .get("booking")
            .and_then(Value::as_str)
            .unwrap_or("optional")
            .to_string();
        if !matches!(booking.as_str(), "none" | "optional" | "required") {
            return Err(DefError::new(
                "/resource/booking",
                "field_config_invalid",
                "resource.booking must be none, optional, or required",
            ));
        }
        Ok(TypeSettings::Resource(ResourceFieldConfig { pool, kinds, booking }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_with_resolver(field, raw, prior, &super::catalog_ctx::BuiltinOnlyResolver)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        match outlet {
            Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
            Outlet::SiteRead | Outlet::SiteSubmit => OutletRule::Reject,
            _ => OutletRule::Value,
        }
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("resource_id").cloned()
    }
}
