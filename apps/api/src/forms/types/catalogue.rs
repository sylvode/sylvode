//! Coded dictionary and versioned hierarchical tree field types:
//! - F05 `coded_value`
//! - F09 `tree_select`

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use sv_rules::RuleKind;

use super::{
    CelType, DefError, FieldType, Outlet, OutletRule, StorageKind, TypeError, TypeSettings,
    catalog_ctx::{CodeLookup, FieldDependencyResolver},
};
use crate::forms::schema::{CodedValueFieldConfig, FormField, TreeSelectFieldConfig};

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
        if !out.iter().any(|e| e == s) {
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

// ----- F05 coded_value ------------------------------------------------------------------------

/// `coded_value`: versioned `(system, version, code)` triple with server-resolved display label.
pub struct CodedValue;

impl CodedValue {
    /// Normalizes a `coded_value` input against a tenant-scoped dictionary resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        prior: Option<&Value>,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.coded_value.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "system" | "version" | "code" => {}
                "type" | "v" | "display" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let system = obj
            .get("system")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::Mismatch)?;
        let version = obj
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::DictionaryVersionInvalid)?;
        // Preserve leading zeros and exact code text (no numeric coercion).
        let code = obj
            .get("code")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.trim() == *s)
            .ok_or(TypeError::Mismatch)?;

        if !cfg.systems.iter().any(|s| s == system) {
            return Err(TypeError::DictionaryVersionInvalid);
        }
        if !cfg.versions.iter().any(|v| v == version) {
            return Err(TypeError::DictionaryVersionInvalid);
        }

        let same_as_prior = prior.and_then(Value::as_object).is_some_and(|p| {
            p.get("system").and_then(Value::as_str) == Some(system)
                && p.get("version").and_then(Value::as_str) == Some(version)
                && p.get("code").and_then(Value::as_str) == Some(code)
        });

        let display = match resolver.resolve_code(system, version, code) {
            CodeLookup::Active { display } => display,
            CodeLookup::Inactive { display } => {
                if same_as_prior {
                    display
                } else {
                    return Err(TypeError::CodeInactive);
                }
            }
            CodeLookup::VersionInvalid => return Err(TypeError::DictionaryVersionInvalid),
            CodeLookup::NotFound => return Err(TypeError::ReferenceUnavailable),
        };

        Ok(json!({
            "type": "coded_value",
            "v": 1,
            "system": system,
            "version": version,
            "code": code,
            "display": display,
        }))
    }
}

impl FieldType for CodedValue {
    fn name(&self) -> &'static str {
        "coded_value"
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
        let obj = parse_config_v1(raw, "coded_value", &["v", "systems", "versions", "binding"])?;
        let systems = required_string_list(obj, "coded_value", "systems")?;
        let versions = required_string_list(obj, "coded_value", "versions")?;
        let binding = obj
            .get("binding")
            .and_then(Value::as_str)
            .unwrap_or("required")
            .to_string();
        if !matches!(binding.as_str(), "required" | "preferred") {
            return Err(DefError::new(
                "/coded_value/binding",
                "field_config_invalid",
                "coded_value.binding must be required or preferred",
            ));
        }
        Ok(TypeSettings::CodedValue(CodedValueFieldConfig {
            systems,
            versions,
            binding,
        }))
    }
    fn normalize(&self, field: &FormField, raw: &Value, prior: Option<&Value>) -> Result<Value, TypeError> {
        Self::normalize_with_resolver(field, raw, prior, &super::catalog_ctx::BuiltinOnlyResolver)
    }
    fn outlet(&self, outlet: Outlet) -> OutletRule {
        match outlet {
            Outlet::Log | Outlet::EventPayload => OutletRule::Omit,
            Outlet::TitleTemplate | Outlet::SiteRead | Outlet::SiteSubmit => OutletRule::Reject,
            _ => OutletRule::Value,
        }
    }
    fn cel_value(&self, _field: &FormField, value: &Value) -> Option<Value> {
        value.get("code").cloned()
    }
}

// ----- F09 tree_select ------------------------------------------------------------------------

/// `tree_select`: versioned tree node selection with canonical sorting, leaf enforcement, and
/// server-derived ancestor paths.
pub struct TreeSelect;

impl TreeSelect {
    /// Normalizes a `tree_select` input against a tenant-scoped tree resolver.
    pub fn normalize_with_resolver(
        field: &FormField,
        raw: &Value,
        resolver: &dyn FieldDependencyResolver,
    ) -> Result<Value, TypeError> {
        let cfg = field.tree_select.as_ref().ok_or(TypeError::FieldConfigInvalid)?;
        let obj = raw.as_object().ok_or(TypeError::Mismatch)?;
        for key in obj.keys() {
            match key.as_str() {
                "tree" | "version" | "ids" => {}
                "type" | "v" | "paths" | "labels" => return Err(TypeError::ServerFieldForbidden),
                _ => return Err(TypeError::UnknownMember),
            }
        }
        let tree_name = obj
            .get("tree")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::Mismatch)?;
        let version = obj
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(TypeError::DictionaryVersionInvalid)?;
        if tree_name != cfg.tree || version != cfg.version {
            return Err(TypeError::DictionaryVersionInvalid);
        }
        let raw_ids = obj.get("ids").and_then(Value::as_array).ok_or(TypeError::Mismatch)?;
        if raw_ids.is_empty() {
            return Err(TypeError::Mismatch);
        }
        if !cfg.multiple && raw_ids.len() > 1 {
            return Err(TypeError::Mismatch);
        }
        if raw_ids.len() > cfg.max_items {
            return Err(TypeError::Mismatch);
        }

        let mut seen = BTreeSet::new();
        let mut ids = Vec::with_capacity(raw_ids.len());
        for item in raw_ids {
            let id = item
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(TypeError::Mismatch)?;
            if !seen.insert(id.to_string()) {
                return Err(TypeError::NodeDuplicate);
            }
            ids.push(id.to_string());
        }
        // Canonical deterministic ordering by stable node ID.
        ids.sort();

        let tree = resolver
            .resolve_tree(tree_name, version)
            .ok_or(TypeError::ReferenceUnavailable)?;

        let mut paths = Vec::with_capacity(ids.len());
        let mut labels = Vec::with_capacity(ids.len());
        for id in &ids {
            let Some(node) = tree.nodes.get(id) else {
                return Err(TypeError::ReferenceUnavailable);
            };
            if cfg.leaf_only && !tree.is_leaf(id) {
                return Err(TypeError::NodeNotLeaf);
            }
            let path = tree.path_of(id).ok_or(TypeError::ReferenceUnavailable)?;
            paths.push(path);
            labels.push(node.label.clone());
        }

        Ok(json!({
            "type": "tree_select",
            "v": 1,
            "tree": tree_name,
            "version": version,
            "ids": ids,
            "paths": paths,
            "labels": labels,
        }))
    }
}

impl FieldType for TreeSelect {
    fn name(&self) -> &'static str {
        "tree_select"
    }
    fn storage(&self) -> StorageKind {
        StorageKind::Json
    }
    fn cel_type(&self) -> Option<CelType> {
        Some(CelType::ListString)
    }
    fn allowed_rules(&self) -> &'static [RuleKind] {
        V2_RULES
    }
    fn parse_settings(&self, raw: &Map<String, Value>) -> Result<TypeSettings, DefError> {
        let obj = parse_config_v1(
            raw,
            "tree_select",
            &["v", "tree", "version", "multiple", "leaf_only", "max_items"],
        )?;
        let tree = obj
            .get("tree")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                DefError::new(
                    "/tree_select/tree",
                    "field_config_invalid",
                    "tree_select.tree must be a non-empty string",
                )
            })?
            .to_string();
        let version = obj
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                DefError::new(
                    "/tree_select/version",
                    "field_config_invalid",
                    "tree_select.version must be a non-empty string",
                )
            })?
            .to_string();
        let multiple = obj.get("multiple").and_then(Value::as_bool).unwrap_or(false);
        let leaf_only = obj.get("leaf_only").and_then(Value::as_bool).unwrap_or(false);
        let max_items = match obj.get("max_items") {
            None => {
                if multiple {
                    32
                } else {
                    1
                }
            }
            Some(v) => {
                let n = v.as_u64().filter(|&n| (1..=200).contains(&n)).ok_or_else(|| {
                    DefError::new(
                        "/tree_select/max_items",
                        "field_config_invalid",
                        "tree_select.max_items must be 1..=200",
                    )
                })?;
                usize::try_from(n).map_err(|_| {
                    DefError::new(
                        "/tree_select/max_items",
                        "field_config_invalid",
                        "tree_select.max_items out of range",
                    )
                })?
            }
        };
        Ok(TypeSettings::TreeSelect(TreeSelectFieldConfig {
            tree,
            version,
            multiple,
            leaf_only,
            max_items,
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
        value.get("ids").cloned()
    }
}
