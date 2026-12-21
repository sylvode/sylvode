//! Contract v2 (`?contract=2` / `X-SV-Field-Contract: 2`) field-type descriptor generator and
//! static contract exporters (`C01`, `C02`).
//!
//! Produces:
//! - Legacy v1 snapshot (`version = 1`, 32 legacy types)
//! - Contract v2 descriptor catalog (`version = 2`, `descriptor_digest`, 44 types × 18 outlets)
//! - JSON Schema bundle for the 12 new field configurations and input/read shapes
//! - Generated TypeScript definitions (`contracts/forms/v2/field-types-v2.ts`)

use std::fmt::Write as _;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{FieldType, LEGACY_TYPE_COUNT, Outlet, REGISTRY};

/// Static v2 metadata per field type name.
#[derive(Clone, Debug)]
pub struct V2TypeMeta {
    pub value_version: u32,
    pub query_ops: &'static [&'static str],
    pub sort_keys: &'static [&'static str],
    pub group_keys: &'static [&'static str],
    pub aggregate_ops: &'static [&'static str],
    pub unique_mode: &'static str,
    pub widget: &'static str,
    pub requires: &'static [&'static str],
}

/// Returns the static v2 metadata for a registered field type.
#[must_use]
pub fn v2_meta(name: &'static str) -> V2TypeMeta {
    match name {
        "quantity" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "lt", "lte", "gt", "gte", "between", "is_empty", "not_empty"],
            sort_keys: &["base_decimal"],
            group_keys: &["unit", "base_unit"],
            aggregate_ops: &["sum", "avg", "min", "max", "count"],
            unique_mode: "unsupported",
            widget: "quantity_input",
            requires: &["unit_set"],
        },
        "date_range" => V2TypeMeta {
            value_version: 1,
            query_ops: &[
                "eq",
                "overlaps",
                "contains",
                "within",
                "adjacent",
                "is_empty",
                "not_empty",
            ],
            sort_keys: &["start", "end", "days"],
            group_keys: &["start"],
            aggregate_ops: &["min_start", "max_end", "sum_days", "count"],
            unique_mode: "unsupported",
            widget: "date_range_picker",
            requires: &[],
        },
        "datetime_range" => V2TypeMeta {
            value_version: 1,
            query_ops: &[
                "eq",
                "overlaps",
                "contains",
                "within",
                "adjacent",
                "is_empty",
                "not_empty",
            ],
            sort_keys: &["start_utc", "end_utc", "elapsed_ms"],
            group_keys: &["zone"],
            aggregate_ops: &["min_start_utc", "max_end_utc", "sum_elapsed_ms", "count"],
            unique_mode: "unsupported",
            widget: "datetime_range_picker",
            requires: &["tzdb"],
        },
        "duration" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "lt", "lte", "gt", "gte", "between", "is_empty", "not_empty"],
            sort_keys: &["ms"],
            group_keys: &[],
            aggregate_ops: &["sum", "avg", "min", "max", "count"],
            unique_mode: "unsupported",
            widget: "duration_input",
            requires: &[],
        },
        "coded_value" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "in", "system_is", "is_empty", "not_empty"],
            sort_keys: &["identity"],
            group_keys: &["system", "version", "code"],
            aggregate_ops: &["count"],
            unique_mode: "identity_triple",
            widget: "coded_select",
            requires: &["dictionary"],
        },
        "numeric_range" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "contains", "overlaps", "within", "is_empty", "not_empty"],
            sort_keys: &["base_lower", "base_upper"],
            group_keys: &["unit"],
            aggregate_ops: &["min_lower", "max_upper", "unbounded_count", "count"],
            unique_mode: "unsupported",
            widget: "numeric_range_input",
            requires: &["unit_set"],
        },
        "percentage" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "lt", "lte", "gt", "gte", "between", "is_empty", "not_empty"],
            sort_keys: &["ratio"],
            group_keys: &[],
            aggregate_ops: &["min", "max", "avg", "weighted_avg", "count"],
            unique_mode: "unsupported",
            widget: "percentage_input",
            requires: &[],
        },
        "multi_currency" => V2TypeMeta {
            value_version: 1,
            query_ops: &["currency_is", "eq", "lt", "lte", "gt", "gte", "is_empty", "not_empty"],
            sort_keys: &["base_decimal", "decimal"],
            group_keys: &["currency", "base_currency"],
            aggregate_ops: &["sum_by_currency", "sum_base", "min_base", "max_base", "count"],
            unique_mode: "unsupported",
            widget: "multi_currency_input",
            requires: &["fx_quotes"],
        },
        "tree_select" => V2TypeMeta {
            value_version: 1,
            query_ops: &["has_any", "has_all", "descendant_of", "is_empty", "not_empty"],
            sort_keys: &["path_single_only"],
            group_keys: &["node_id"],
            aggregate_ops: &["distinct_record_count"],
            unique_mode: "unsupported",
            widget: "tree_picker",
            requires: &["tree_dataset"],
        },
        "resource" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "in", "pool_is", "is_empty", "not_empty"],
            sort_keys: &["identity"],
            group_keys: &["pool", "resource_id"],
            aggregate_ops: &["count"],
            unique_mode: "pool_resource_id",
            widget: "resource_picker",
            requires: &["resource_pool"],
        },
        "geometry" => V2TypeMeta {
            value_version: 1,
            query_ops: &[
                "intersects",
                "within",
                "covers",
                "bbox_intersects",
                "is_empty",
                "not_empty",
            ],
            sort_keys: &[],
            group_keys: &[],
            aggregate_ops: &["count"],
            unique_mode: "unsupported",
            widget: "geometry_editor",
            requires: &["postgis"],
        },
        "external_reference" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "in", "connection_is", "is_empty", "not_empty"],
            sort_keys: &["identity"],
            group_keys: &["connection", "kind"],
            aggregate_ops: &["count"],
            unique_mode: "connection_kind_external_id",
            widget: "external_reference_picker",
            requires: &["external_connection"],
        },
        // Legacy 32 field types.
        "number" | "integer" | "amount" | "rating" | "progress" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "neq", "lt", "lte", "gt", "gte", "is_empty", "not_empty"],
            sort_keys: &["value"],
            group_keys: &["value"],
            aggregate_ops: &["sum", "avg", "min", "max", "count"],
            unique_mode: "scalar",
            widget: name,
            requires: &[],
        },
        "date" | "datetime" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "neq", "lt", "lte", "gt", "gte", "is_empty", "not_empty"],
            sort_keys: &["value"],
            group_keys: &["value"],
            aggregate_ops: &["min", "max", "count"],
            unique_mode: "scalar",
            widget: name,
            requires: &[],
        },
        "boolean" => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "is_empty", "not_empty"],
            sort_keys: &["value"],
            group_keys: &["value"],
            aggregate_ops: &["count"],
            unique_mode: "unsupported",
            widget: "boolean",
            requires: &[],
        },
        "attachment" | "image" | "signature" | "location" | "child_table" | "secret" | "payment" => V2TypeMeta {
            value_version: 1,
            query_ops: &[],
            sort_keys: &[],
            group_keys: &[],
            aggregate_ops: &[],
            unique_mode: "unsupported",
            widget: name,
            requires: &[],
        },
        _ => V2TypeMeta {
            value_version: 1,
            query_ops: &["eq", "neq", "contains", "is_empty", "not_empty"],
            sort_keys: &["value"],
            group_keys: &["value"],
            aggregate_ops: &["count"],
            unique_mode: "scalar",
            widget: name,
            requires: &[],
        },
    }
}

fn settings_schema_for(name: &str) -> Value {
    match name {
        "quantity" => json!({
            "type": "object",
            "required": ["v", "dimension", "units", "base_unit", "unit_set"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "dimension": {"type": "string", "minLength": 1},
                "units": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                "base_unit": {"type": "string", "minLength": 1},
                "unit_set": {"type": "string", "minLength": 1},
                "scale": {"type": "integer", "minimum": 0, "maximum": 12},
                "allow_negative": {"type": "boolean"}
            }
        }),
        "date_range" => json!({
            "type": "object",
            "required": ["v", "bounds"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "bounds": {"const": "[)"},
                "max_days": {"type": "integer", "minimum": 1},
                "zone": {"type": "string", "minLength": 1}
            }
        }),
        "datetime_range" => json!({
            "type": "object",
            "required": ["v", "bounds", "precision"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "bounds": {"const": "[)"},
                "zones": {"type": "array", "items": {"type": "string", "minLength": 1}},
                "precision": {"const": "ms"}
            }
        }),
        "duration" => json!({
            "type": "object",
            "required": ["v"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "allow_negative": {"type": "boolean"},
                "max_ms": {"type": "string", "pattern": "^[0-9]+$"},
                "display_unit": {"enum": ["ms", "s", "min", "h"]}
            }
        }),
        "coded_value" => json!({
            "type": "object",
            "required": ["v", "systems", "versions"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "systems": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                "versions": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                "binding": {"enum": ["required", "preferred"]}
            }
        }),
        "numeric_range" => json!({
            "type": "object",
            "required": ["v", "dimension", "base_unit", "unit_set", "units"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "dimension": {"type": "string", "minLength": 1},
                "base_unit": {"type": "string", "minLength": 1},
                "unit_set": {"type": "string", "minLength": 1},
                "units": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                "scale": {"type": "integer", "minimum": 0, "maximum": 12},
                "allow_unbounded": {"type": "boolean"}
            }
        }),
        "percentage" => json!({
            "type": "object",
            "required": ["v"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "min_ratio": {"type": "string"},
                "max_ratio": {"type": "string"},
                "scale": {"type": "integer", "minimum": 0, "maximum": 12},
                "display_decimals": {"type": "integer", "minimum": 0, "maximum": 12}
            }
        }),
        "multi_currency" => json!({
            "type": "object",
            "required": ["v", "currencies", "base_currency"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "currencies": {"type": "array", "minItems": 1, "items": {"type": "string", "pattern": "^[A-Z]{3}$"}},
                "base_currency": {"type": "string", "pattern": "^[A-Z]{3}$"},
                "rate_policy": {"enum": ["posted_at", "quote_id"]},
                "allow_negative": {"type": "boolean"}
            }
        }),
        "tree_select" => json!({
            "type": "object",
            "required": ["v", "tree", "version"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "tree": {"type": "string", "minLength": 1},
                "version": {"type": "string", "minLength": 1},
                "multiple": {"type": "boolean"},
                "leaf_only": {"type": "boolean"},
                "max_items": {"type": "integer", "minimum": 1, "maximum": 200}
            }
        }),
        "resource" => json!({
            "type": "object",
            "required": ["v", "pool", "kinds"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "pool": {"type": "string", "minLength": 1},
                "kinds": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                "booking": {"enum": ["none", "optional", "required"]}
            }
        }),
        "geometry" => json!({
            "type": "object",
            "required": ["v", "shapes"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "srid": {"const": 4326},
                "shapes": {"type": "array", "minItems": 1, "items": {"enum": ["Point", "LineString", "Polygon", "MultiPolygon"]}},
                "max_vertices": {"type": "integer", "minimum": 1, "maximum": 50000}
            }
        }),
        "external_reference" => json!({
            "type": "object",
            "required": ["v", "connection", "kinds"],
            "additionalProperties": false,
            "properties": {
                "v": {"const": 1},
                "connection": {"type": "string", "minLength": 1},
                "kinds": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                "resolution": {"enum": ["verified", "unverified"]}
            }
        }),
        _ => json!({"type": "object"}),
    }
}

fn input_schema_for(name: &str) -> Value {
    match name {
        "quantity" => json!({
            "type": "object",
            "required": ["decimal", "unit"],
            "additionalProperties": false,
            "properties": {
                "decimal": {"type": "string"},
                "unit": {"type": "string"}
            }
        }),
        "date_range" => json!({
            "type": "object",
            "required": ["start", "end"],
            "additionalProperties": false,
            "properties": {
                "start": {"type": "string", "format": "date"},
                "end": {"type": "string", "format": "date"}
            }
        }),
        "datetime_range" => json!({
            "type": "object",
            "required": ["start", "end", "zone"],
            "additionalProperties": false,
            "properties": {
                "start": {"type": "string", "format": "date-time"},
                "end": {"type": "string", "format": "date-time"},
                "zone": {"type": "string"}
            }
        }),
        "duration" => json!({
            "type": "object",
            "required": ["ms"],
            "additionalProperties": false,
            "properties": {
                "ms": {"type": "string", "pattern": "^-?[0-9]+$"}
            }
        }),
        "coded_value" => json!({
            "type": "object",
            "required": ["system", "version", "code"],
            "additionalProperties": false,
            "properties": {
                "system": {"type": "string"},
                "version": {"type": "string"},
                "code": {"type": "string"}
            }
        }),
        "numeric_range" => json!({
            "type": "object",
            "required": ["lower", "upper", "lower_inc", "upper_inc", "unit"],
            "additionalProperties": false,
            "properties": {
                "lower": {"type": ["string", "null"]},
                "upper": {"type": ["string", "null"]},
                "lower_inc": {"type": "boolean"},
                "upper_inc": {"type": "boolean"},
                "unit": {"type": "string"}
            }
        }),
        "percentage" => json!({
            "type": "object",
            "required": ["ratio"],
            "additionalProperties": false,
            "properties": {
                "ratio": {"type": "string"}
            }
        }),
        "multi_currency" => json!({
            "type": "object",
            "required": ["decimal", "currency", "posted_at"],
            "additionalProperties": false,
            "properties": {
                "decimal": {"type": "string"},
                "currency": {"type": "string"},
                "posted_at": {"type": "string", "format": "date-time"},
                "quote_id": {"type": "string"}
            }
        }),
        "tree_select" => json!({
            "type": "object",
            "required": ["tree", "version", "ids"],
            "additionalProperties": false,
            "properties": {
                "tree": {"type": "string"},
                "version": {"type": "string"},
                "ids": {"type": "array", "minItems": 1, "items": {"type": "string"}}
            }
        }),
        "resource" => json!({
            "type": "object",
            "required": ["pool", "resource_id"],
            "additionalProperties": false,
            "properties": {
                "pool": {"type": "string"},
                "resource_id": {"type": "string"}
            }
        }),
        "geometry" => json!({
            "type": "object",
            "required": ["geojson"],
            "additionalProperties": false,
            "properties": {
                "geojson": {"type": "object", "required": ["type", "coordinates"]}
            }
        }),
        "external_reference" => json!({
            "type": "object",
            "required": ["connection", "kind", "external_id"],
            "additionalProperties": false,
            "properties": {
                "connection": {"type": "string"},
                "kind": {"type": "string"},
                "external_id": {"type": "string"},
                "revision": {"type": "string"}
            }
        }),
        _ => json!({}),
    }
}

fn read_schema_for(name: &str) -> Value {
    match name {
        "quantity" => json!({
            "type": "object",
            "required": ["type", "v", "decimal", "unit", "base_decimal", "base_unit", "unit_set"],
            "properties": {
                "type": {"const": "quantity"},
                "v": {"const": 1},
                "decimal": {"type": "string"},
                "unit": {"type": "string"},
                "base_decimal": {"type": "string"},
                "base_unit": {"type": "string"},
                "unit_set": {"type": "string"}
            }
        }),
        "date_range" => json!({
            "type": "object",
            "required": ["type", "v", "start", "end", "days"],
            "properties": {
                "type": {"const": "date_range"},
                "v": {"const": 1},
                "start": {"type": "string"},
                "end": {"type": "string"},
                "days": {"type": "integer"}
            }
        }),
        "datetime_range" => json!({
            "type": "object",
            "required": ["type", "v", "start", "end", "zone", "start_utc", "end_utc", "elapsed_ms"],
            "properties": {
                "type": {"const": "datetime_range"},
                "v": {"const": 1},
                "start": {"type": "string"},
                "end": {"type": "string"},
                "zone": {"type": "string"},
                "start_utc": {"type": "string"},
                "end_utc": {"type": "string"},
                "elapsed_ms": {"type": "string"}
            }
        }),
        "duration" => json!({
            "type": "object",
            "required": ["type", "v", "ms"],
            "properties": {
                "type": {"const": "duration"},
                "v": {"const": 1},
                "ms": {"type": "string"}
            }
        }),
        "coded_value" => json!({
            "type": "object",
            "required": ["type", "v", "system", "version", "code", "display"],
            "properties": {
                "type": {"const": "coded_value"},
                "v": {"const": 1},
                "system": {"type": "string"},
                "version": {"type": "string"},
                "code": {"type": "string"},
                "display": {"type": "string"}
            }
        }),
        "numeric_range" => json!({
            "type": "object",
            "required": ["type", "v", "lower", "upper", "lower_inc", "upper_inc", "unit", "base_lower", "base_upper", "base_unit", "unit_set"],
            "properties": {
                "type": {"const": "numeric_range"},
                "v": {"const": 1},
                "lower": {"type": ["string", "null"]},
                "upper": {"type": ["string", "null"]},
                "lower_inc": {"type": "boolean"},
                "upper_inc": {"type": "boolean"},
                "unit": {"type": "string"},
                "base_lower": {"type": ["string", "null"]},
                "base_upper": {"type": ["string", "null"]},
                "base_unit": {"type": "string"},
                "unit_set": {"type": "string"}
            }
        }),
        "percentage" => json!({
            "type": "object",
            "required": ["type", "v", "ratio"],
            "properties": {
                "type": {"const": "percentage"},
                "v": {"const": 1},
                "ratio": {"type": "string"}
            }
        }),
        "multi_currency" => json!({
            "type": "object",
            "required": ["type", "v", "decimal", "currency", "posted_at", "quote_id", "base_currency", "base_decimal", "rate", "direction", "source", "effective_at", "rounding"],
            "properties": {
                "type": {"const": "multi_currency"},
                "v": {"const": 1},
                "decimal": {"type": "string"},
                "currency": {"type": "string"},
                "posted_at": {"type": "string"},
                "quote_id": {"type": "string"},
                "base_currency": {"type": "string"},
                "base_decimal": {"type": "string"},
                "rate": {"type": "string"},
                "direction": {"type": "string"},
                "source": {"type": "string"},
                "effective_at": {"type": "string"},
                "rounding": {"const": "half_up"}
            }
        }),
        "tree_select" => json!({
            "type": "object",
            "required": ["type", "v", "tree", "version", "ids", "paths", "labels"],
            "properties": {
                "type": {"const": "tree_select"},
                "v": {"const": 1},
                "tree": {"type": "string"},
                "version": {"type": "string"},
                "ids": {"type": "array", "items": {"type": "string"}},
                "paths": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}},
                "labels": {"type": "array", "items": {"type": "string"}}
            }
        }),
        "resource" => json!({
            "type": "object",
            "required": ["type", "v", "pool", "resource_id", "kind", "label", "revision"],
            "properties": {
                "type": {"const": "resource"},
                "v": {"const": 1},
                "pool": {"type": "string"},
                "resource_id": {"type": "string"},
                "kind": {"type": "string"},
                "label": {"type": "string"},
                "revision": {"type": "string"}
            }
        }),
        "geometry" => json!({
            "type": "object",
            "required": ["type", "v", "geojson", "bbox"],
            "properties": {
                "type": {"const": "geometry"},
                "v": {"const": 1},
                "geojson": {"type": "object"},
                "bbox": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}}
            }
        }),
        "external_reference" => json!({
            "type": "object",
            "required": ["type", "v", "connection", "kind", "external_id"],
            "properties": {
                "type": {"const": "external_reference"},
                "v": {"const": 1},
                "connection": {"type": "string"},
                "kind": {"type": "string"},
                "external_id": {"type": "string"},
                "revision": {"type": "string"},
                "label": {"type": "string"}
            }
        }),
        _ => json!({}),
    }
}

fn descriptor_entry_v2(ty: &dyn FieldType) -> Value {
    let outlets = Outlet::ALL
        .iter()
        .map(|outlet| (outlet.name().to_string(), json!(ty.outlet(*outlet))))
        .collect::<Map<String, Value>>();
    let meta = v2_meta(ty.name());
    let allowed_rules = ty.allowed_rules().iter().map(|kind| kind.name()).collect::<Vec<_>>();
    json!({
        "name": ty.name(),
        "value_version": meta.value_version,
        "storage": ty.storage(),
        "cel_type": ty.cel_type(),
        "allowed_rules": allowed_rules,
        "rule_ops": allowed_rules,
        "normalize_ops": ty.normalize_ops(),
        "transform_ops": ty.transform_ops(),
        "settings_schema": settings_schema_for(ty.name()),
        "input_schema": input_schema_for(ty.name()),
        "read_schema": read_schema_for(ty.name()),
        "query_ops": meta.query_ops,
        "sort_keys": meta.sort_keys,
        "group_keys": meta.group_keys,
        "aggregate_ops": meta.aggregate_ops,
        "unique_mode": meta.unique_mode,
        "portability": ty.portable(),
        "outlets": outlets,
        "widget": meta.widget,
        "requires": meta.requires,
        "maskable": ty.maskable(),
    })
}

/// Deterministic SHA-256 hex digest over the canonical JCS JSON of all 44 v2 descriptors.
#[must_use]
pub fn descriptor_digest_v2() -> String {
    let types = REGISTRY.iter().map(|ty| descriptor_entry_v2(*ty)).collect::<Vec<_>>();
    let canonical = serde_jcs::to_string(&Value::Array(types)).unwrap_or_default();
    let hash = Sha256::digest(canonical.as_bytes());
    hex::encode(hash)
}

/// Static legacy v1 snapshot document (without runtime secret flags) for `contracts/forms/v2/`.
#[must_use]
pub fn static_v1_snapshot() -> Value {
    let types = REGISTRY
        .iter()
        .take(LEGACY_TYPE_COUNT)
        .map(|ty| {
            let outlets = Outlet::ALL
                .iter()
                .map(|outlet| (outlet.name().to_string(), json!(ty.outlet(*outlet))))
                .collect::<Map<String, Value>>();
            json!({
                "name": ty.name(),
                "storage": ty.storage(),
                "cel_type": ty.cel_type(),
                "allowed_rules": ty.allowed_rules().iter().map(|kind| kind.name()).collect::<Vec<_>>(),
                "normalize_ops": ty.normalize_ops(),
                "transform_ops": ty.transform_ops(),
                "outlets": outlets,
                "maskable": ty.maskable(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "version": 1,
        "types": types,
    })
}

/// Static contract v2 descriptor catalog (without runtime secret flags) for `contracts/forms/v2/`.
#[must_use]
pub fn static_v2_document() -> Value {
    let types = REGISTRY.iter().map(|ty| descriptor_entry_v2(*ty)).collect::<Vec<_>>();
    let canonical = serde_jcs::to_string(&Value::Array(types.clone())).unwrap_or_default();
    let digest = hex::encode(Sha256::digest(canonical.as_bytes()));
    json!({
        "version": 2,
        "descriptor_digest": digest,
        "type_count": types.len(),
        "outlet_count": Outlet::ALL.len(),
        "types": types,
    })
}

/// Runtime `GET /api/v1/field-types?contract=2` document including runtime secret flags.
#[must_use]
pub fn descriptor_document_v2() -> Value {
    let mut doc = static_v2_document();
    let secrets = &crate::config::runtime().forms_secrets;
    if let Some(obj) = doc.as_object_mut() {
        obj.insert(
            "secret".to_string(),
            json!({
                "configured": secrets.ring().is_some(),
                "plain_http_allowed": secrets.allow_plain_http(),
            }),
        );
    }
    doc
}

/// JSON Schema bundle for the 12 new field types' config, input, and read structures.
#[must_use]
pub fn v2_json_schema_bundle() -> Value {
    let mut defs = Map::new();
    for ty in REGISTRY.iter().skip(LEGACY_TYPE_COUNT) {
        let name = ty.name();
        defs.insert(format!("{name}_settings"), settings_schema_for(name));
        defs.insert(format!("{name}_input"), input_schema_for(name));
        defs.insert(format!("{name}_read"), read_schema_for(name));
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Sylvode Form Field Contract v2",
        "version": 2,
        "descriptor_digest": descriptor_digest_v2(),
        "$defs": defs,
    })
}

/// Generates TypeScript type unions, capability tables, and 18-outlet matrix from the live Rust
/// `REGISTRY` (`contracts/forms/v2/field-types-v2.ts`).
#[must_use]
pub fn generate_typescript_contract() -> String {
    let doc = static_v2_document();
    let digest = doc.get("descriptor_digest").and_then(Value::as_str).unwrap_or_default();
    let all_names = REGISTRY.iter().map(|t| t.name()).collect::<Vec<_>>();
    let legacy_names = REGISTRY
        .iter()
        .take(LEGACY_TYPE_COUNT)
        .map(|t| t.name())
        .collect::<Vec<_>>();
    let v2_names = REGISTRY
        .iter()
        .skip(LEGACY_TYPE_COUNT)
        .map(|t| t.name())
        .collect::<Vec<_>>();

    let quote_union = |names: &[&str]| {
        names
            .iter()
            .map(|n| format!("  | '{n}'"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let quote_array = |names: &[&str]| names.iter().map(|n| format!("  '{n}',")).collect::<Vec<_>>().join("\n");

    let mut matrix_entries = String::new();
    for ty in REGISTRY {
        let meta = v2_meta(ty.name());
        let outlets = Outlet::ALL
            .iter()
            .map(|o| {
                let rule = serde_json::to_string(&ty.outlet(*o)).unwrap_or_else(|_| "\"reject\"".to_string());
                format!("{}: {}", o.name(), rule)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let qops = serde_json::to_string(&meta.query_ops).unwrap_or_else(|_| "[]".to_string());
        let skeys = serde_json::to_string(&meta.sort_keys).unwrap_or_else(|_| "[]".to_string());
        let gkeys = serde_json::to_string(&meta.group_keys).unwrap_or_else(|_| "[]".to_string());
        let aops = serde_json::to_string(&meta.aggregate_ops).unwrap_or_else(|_| "[]".to_string());
        let reqs = serde_json::to_string(&meta.requires).unwrap_or_else(|_| "[]".to_string());
        let _ = writeln!(
            matrix_entries,
            "  '{}': {{ value_version: {}, widget: '{}', unique_mode: '{}', query_ops: {}, sort_keys: {}, group_keys: {}, aggregate_ops: {}, requires: {}, outlets: {{ {} }} }},",
            ty.name(),
            meta.value_version,
            meta.widget,
            meta.unique_mode,
            qops,
            skeys,
            gkeys,
            aops,
            reqs,
            outlets
        );
    }

    format!(
        "// Generated from apps/api/src/forms/types via `cargo run -p api --bin export_field_contracts -- --write`.\n\
         // Do not edit by hand.\n\n\
         export const FIELD_CONTRACT_VERSION = 2 as const;\n\
         export const FIELD_DESCRIPTOR_DIGEST = '{digest}' as const;\n\n\
         export const LEGACY_FIELD_TYPE_NAMES = [\n{legacy_arr}\n] as const;\n\n\
         export const V2_EXTENDED_FIELD_TYPE_NAMES = [\n{v2_arr}\n] as const;\n\n\
         export const ALL_FIELD_TYPE_NAMES = [\n{all_arr}\n] as const;\n\n\
         export type LegacyFieldTypeName =\n{legacy_union};\n\n\
         export type V2ExtendedFieldTypeName =\n{v2_union};\n\n\
         export type FieldTypeName =\n{all_union};\n\n\
         export type OutletName =\n  | 'record_read'\n  | 'list'\n  | 'filter'\n  | 'sort'\n  | 'group'\n  | 'formula'\n  | 'condition_source'\n  | 'title_template'\n  | 'default_value'\n  | 'export'\n  | 'import'\n  | 'event_payload'\n  | 'plugin_input'\n  | 'flow_conversion'\n  | 'flow_summary'\n  | 'site_read'\n  | 'site_submit'\n  | 'log';\n\n\
         export type OutletRule = 'value' | 'marker' | 'omit' | 'reject';\n\n\
         export interface FieldTypeCapability {{\n\
           readonly value_version: number;\n\
           readonly widget: string;\n\
           readonly unique_mode: string;\n\
           readonly query_ops: readonly string[];\n\
           readonly sort_keys: readonly string[];\n\
           readonly group_keys: readonly string[];\n\
           readonly aggregate_ops: readonly string[];\n\
           readonly requires: readonly string[];\n\
           readonly outlets: Readonly<Record<OutletName, OutletRule>>;\n\
         }}\n\n\
         export const FIELD_TYPE_CAPABILITIES: Readonly<Record<FieldTypeName, FieldTypeCapability>> = {{\n{matrix_entries}}};\n",
        legacy_arr = quote_array(&legacy_names),
        v2_arr = quote_array(&v2_names),
        all_arr = quote_array(&all_names),
        legacy_union = quote_union(&legacy_names),
        v2_union = quote_union(&v2_names),
        all_union = quote_union(&all_names),
    )
}
