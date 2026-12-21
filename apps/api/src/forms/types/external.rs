//! External system object reference field type (F12 `external_reference`).
//!
//! Strictly identifies an object by `(connection, kind, external_id)` with optional `revision`,
//! preserves leading zeros, refuses caller-supplied URLs, headers, secrets, or server-derived
//! labels, and verifies against an authorized tenant connection cache when `resolution = verified`.

use serde_json::{Map, Value, json};
use sv_rules::RuleKind;

use super::{
    CelType, DefError, FieldType, Outlet, OutletRule, StorageKind, TypeError, TypeSettings,
    catalog_ctx::{ExternalLookup, FieldDependencyResolver},
};
use crate::forms::schema::{ExternalReferenceFieldConfig, FormField};

const V2_RULES: &[RuleKind] = &[RuleKind::Cel, RuleKind::Plugin];

/// `external_reference`: governed pointer to an object in an approved tenant connector.
pub struct ExternalReference;

impl ExternalReference {
    /// Normalizes an `external_reference` input against a tenant-scoped external cache resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.external_reference.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "connection" | "kind" | "external_id" | "revision" => {}
                "type" | "v" | "label" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let connection = obj
            .get("connection")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::ReferenceUnavailable)?;
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::ReferenceUnavailable)?;
        // Case-sensitive string preserving leading zeros (e.g. `"00017"`).
        let external_id = obj
            .get("external_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.trim() == *s)
            .ok_or(TypeError::Mismatch)?;
        let revision = match obj.get("revision") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or(TypeError::Mismatch)?,
            ),
        };

        if connection != cfg.connection || !cfg.kinds.iter().any(|k| k == kind) {
            return Err(TypeError::ReferenceUnavailable);
        }

        let (label, resolved_rev) = if cfg.resolution == "verified" {
            match resolver.resolve_external(connection, kind, external_id, revision) {
                ExternalLookup::Verified { label, revision: rev } => {
                    (Some(label), rev.or_else(|| revision.map(str::to_string)))
                }
                ExternalLookup::Unavailable => return Err(TypeError::ReferenceUnavailable),
            }
        } else {
            match resolver.resolve_external(connection, kind, external_id, revision) {
                ExternalLookup::Verified { label, revision: rev } => {
                    (Some(label), rev.or_else(|| revision.map(str::to_string)))
                }
                ExternalLookup::Unavailable => (None, revision.map(str::to_string)),
            }
        };

        let mut out = Map::new();
        out.insert("type".to_string(), json!("external_reference"));
        out.insert("v".to_string(), json!(1));
        out.insert("connection".to_string(), json!(connection));
        out.insert("kind".to_string(), json!(kind));
        out.insert("external_id".to_string(), json!(external_id));
        if let Some(rev) = resolved_rev {
            out.insert("revision".to_string(), json!(rev));
        }
        if let Some(lbl) = label {
            out.insert("label".to_string(), json!(lbl));
        }
        Ok(Value::Object(out))
    }
}

impl FieldType for ExternalReference {
    fn name(&self) -> &'static str {
        "external_reference"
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
        let obj = raw
            .get("external_reference")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                DefError::new(
                    "/external_reference",
                    "field_config_invalid",
                    "external_reference config object is required",
                )
            })?;
        if obj.get("v").and_then(Value::as_u64) != Some(1) {
            return Err(DefError::new(
                "/external_reference/v",
                "field_config_invalid",
                "external_reference.v must be 1",
            ));
        }
        for k in obj.keys() {
            if !matches!(k.as_str(), "v" | "connection" | "kinds" | "resolution") {
                return Err(DefError::new(
                    format!("/external_reference/{k}"),
                    "field_config_invalid",
                    format!("unknown external_reference config key: {k}"),
                ));
            }
        }
        let connection = obj
            .get("connection")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                DefError::new(
                    "/external_reference/connection",
                    "field_config_invalid",
                    "external_reference.connection must be a non-empty string",
                )
            })?
            .to_string();
        let kinds_arr = obj.get("kinds").and_then(Value::as_array).ok_or_else(|| {
            DefError::new(
                "/external_reference/kinds",
                "field_config_invalid",
                "external_reference.kinds must be a non-empty array",
            )
        })?;
        let mut kinds = Vec::with_capacity(kinds_arr.len());
        for item in kinds_arr {
            let k = item.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                DefError::new(
                    "/external_reference/kinds",
                    "field_config_invalid",
                    "external_reference.kinds items must be non-empty strings",
                )
            })?;
            if !kinds.iter().any(|e| e == k) {
                kinds.push(k.to_string());
            }
        }
        if kinds.is_empty() {
            return Err(DefError::new(
                "/external_reference/kinds",
                "field_config_invalid",
                "external_reference.kinds must not be empty",
            ));
        }
        let resolution = obj
            .get("resolution")
            .and_then(Value::as_str)
            .unwrap_or("verified")
            .to_string();
        if !matches!(resolution.as_str(), "verified" | "unverified") {
            return Err(DefError::new(
                "/external_reference/resolution",
                "field_config_invalid",
                "external_reference.resolution must be verified or unverified",
            ));
        }
        Ok(TypeSettings::ExternalReference(ExternalReferenceFieldConfig {
            connection,
            kinds,
            resolution,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, _prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_with_resolver(field, raw, &super::catalog_ctx::BuiltinOnlyResolver)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        match outlet {
            Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
            Outlet::TitleTemplate | Outlet::SiteRead | Outlet::SiteSubmit => OutletRule::Reject,
            _ => OutletRule::Value,
        }
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("external_id").cloned()
    }
}
