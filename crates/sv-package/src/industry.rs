//! `sv.industry.v1` package industry contract descriptor and strict validator.

use std::collections::{BTreeMap, BTreeSet};

use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ErrorCode, PackageError, Result};
use crate::manifest::Bind;

/// Canonical schema identifier for `contents/industry.json`.
pub const INDUSTRY_CONTRACT_SCHEMA: &str = "sv.industry.v1";
/// Canonical file path inside a package archive.
pub const INDUSTRY_CONTRACT_PATH: &str = "contents/industry.json";
/// Maximum uncompressed size of `contents/industry.json` (128 KiB).
pub const MAX_INDUSTRY_CONTRACT_BYTES: u64 = 128 * 1024;
/// Maximum number of field / service / dependency / `public_fields` declarations.
const MAX_INDUSTRY_ITEMS: usize = 128;

/// Closed set of built-in industry domain service identifiers (`D01–D12`).
pub const KNOWN_INDUSTRY_SERVICES: &[&str] = &[
    "units_packaging",
    "catalog_tree",
    "calendar_sla",
    "scheduling",
    "finance_ledger",
    "inventory_lots",
    "payment_print",
    "spatial_bounds",
    "external_master",
    "delivery_signoff",
    "device_telemetry",
    "ticket_sla",
];

/// Closed set of industry dataset / dependency kinds.
pub const KNOWN_DEPENDENCY_KINDS: &[&str] = &[
    "unit_set",
    "code_system",
    "tree",
    "calendar",
    "resource_pool",
    "fx_book",
    "connector",
    "package",
];

/// Known contract v2 field types (32 legacy + 12 industry types = 44 total).
pub const KNOWN_FIELD_TYPES_V2: &[&str] = &[
    // Legacy 32
    "text",
    "textarea",
    "rich_text",
    "number",
    "integer",
    "amount",
    "rating",
    "progress",
    "date",
    "datetime",
    "single_select",
    "multi_select",
    "boolean",
    "email",
    "phone",
    "url",
    "member",
    "members",
    "file",
    "image",
    "relation",
    "rollup",
    "lookup",
    "formula",
    "autonumber",
    "signature",
    "address",
    "location",
    "scan",
    "json",
    "payment",
    "secret",
    // Industry v2 12
    "quantity",
    "date_range",
    "datetime_range",
    "duration",
    "coded_value",
    "numeric_range",
    "percentage",
    "multi_currency",
    "tree_select",
    "resource",
    "geometry",
    "external_reference",
];

/// Forbidden keys anywhere in `contents/industry.json` (blocks secret/URL/SQL smuggling).
const FORBIDDEN_SMUGGLE_KEYS: &[&str] = &[
    "password",
    "secret",
    "api_key",
    "token",
    "private_key",
    "sql",
    "script",
    "webhook_url",
    "endpoint_url",
    "__proto__",
    "constructor",
    "prototype",
];

/// Manifest-level declaration (`sv-package.json#industry_contract`).
///
/// Older parsers that do not know `industry_contract` reject the manifest via `deny_unknown_fields`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndustryContract {
    /// Contract descriptor version (currently `1`).
    pub version: u32,
    /// Relative archive path (must be `contents/industry.json`).
    pub path: String,
    /// Required field contract version (must be `2`).
    pub field_contract: u32,
    /// Whether this contract is mandatory for host activation.
    #[serde(default = "default_true")]
    pub required: bool,
}

const fn default_true() -> bool {
    true
}

/// Field binding requirement inside `contents/industry.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndustryFieldReq {
    pub bind: String,
    pub key: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub requires: Value,
}

/// Closed-set industry service binding inside `contents/industry.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndustryServiceBinding {
    pub id: String,
    pub version: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub release_on: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
}

/// Pinned dataset or service dependency inside `contents/industry.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndustryDependency {
    pub kind: String,
    pub id: String,
    pub revision: String,
}

/// Explicit incremental upgrade migration note inside `contents/industry.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndustryMigrationHint {
    pub bind: String,
    pub target_field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_field: Option<String>,
    pub mode: String,
    pub note: String,
}

/// Root document of `contents/industry.json` (`sv.industry.v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndustryContractDoc {
    pub schema: String,
    pub profile: String,
    pub profile_version: String,
    #[serde(default)]
    pub fields: Vec<IndustryFieldReq>,
    #[serde(default)]
    pub services: Vec<IndustryServiceBinding>,
    #[serde(default)]
    pub dependencies: Vec<IndustryDependency>,
    #[serde(default)]
    pub public_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrations: Vec<IndustryMigrationHint>,
}

fn bad(msg: impl Into<String>) -> PackageError {
    PackageError::new(ErrorCode::ManifestInvalid, msg)
}

fn slug_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

fn ident_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn check_no_smuggling(val: &Value, path: &str, depth: usize) -> Result<()> {
    if depth > 8 {
        return Err(bad(format!("{path} exceeds maximum nesting depth of 8")));
    }
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if FORBIDDEN_SMUGGLE_KEYS.contains(&lower.as_str()) {
                    return Err(bad(format!("{path}.{k}: forbidden key in industry contract")));
                }
                check_no_smuggling(v, &format!("{path}.{k}"), depth + 1)?;
            }
        }
        Value::Array(items) => {
            if items.len() > MAX_INDUSTRY_ITEMS {
                return Err(bad(format!("{path} lists more than {MAX_INDUSTRY_ITEMS} items")));
            }
            for item in items {
                check_no_smuggling(item, path, depth + 1)?;
            }
        }
        Value::String(s) => {
            if s.len() > 512 || s.contains('\0') {
                return Err(bad(format!("{path} string is too long or contains NUL")));
            }
            let lower = s.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                return Err(bad(format!(
                    "{path}: raw URLs are forbidden inside contents/industry.json"
                )));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Validates the manifest-level `industry_contract` declaration.
///
/// # Errors
/// `manifest_invalid` when version, path, `field_contract`, or files linkage is invalid.
pub fn validate_contract_decl(contract: &IndustryContract, files: &BTreeMap<String, String>) -> Result<()> {
    if contract.version != 1 {
        return Err(bad("industry_contract.version must be 1"));
    }
    if contract.path != INDUSTRY_CONTRACT_PATH {
        return Err(bad(format!(
            "industry_contract.path must be `{INDUSTRY_CONTRACT_PATH}`"
        )));
    }
    if contract.field_contract != 2 {
        return Err(bad("industry_contract.field_contract must be 2"));
    }
    if !files.contains_key(&contract.path) {
        return Err(bad(format!(
            "industry_contract references `{}`, which is missing from files",
            contract.path
        )));
    }
    Ok(())
}

/// Parses and strictly validates `contents/industry.json` against the package's declared binds.
///
/// # Errors
/// `manifest_invalid` on JSON, schema, bind, service, dependency, or smuggling violations.
pub fn parse_and_validate_industry_doc(bytes: &[u8], binds: &BTreeMap<String, Bind>) -> Result<IndustryContractDoc> {
    if bytes.len() as u64 > MAX_INDUSTRY_CONTRACT_BYTES {
        return Err(bad(format!(
            "`{INDUSTRY_CONTRACT_PATH}` exceeds {MAX_INDUSTRY_CONTRACT_BYTES} bytes"
        )));
    }
    let raw = crate::strict::parse_manifest(bytes)?;
    check_no_smuggling(&raw, INDUSTRY_CONTRACT_PATH, 1)?;
    let doc: IndustryContractDoc = serde_json::from_value(raw)
        .map_err(|e| bad(format!("`{INDUSTRY_CONTRACT_PATH}` invalid sv.industry.v1 shape: {e}")))?;

    if doc.schema != INDUSTRY_CONTRACT_SCHEMA {
        return Err(bad(format!(
            "`{INDUSTRY_CONTRACT_PATH}` schema must be `{INDUSTRY_CONTRACT_SCHEMA}`"
        )));
    }
    if !slug_ok(&doc.profile, 64) {
        return Err(bad(format!(
            "`{INDUSTRY_CONTRACT_PATH}` invalid profile `{}`",
            doc.profile
        )));
    }
    Version::parse(&doc.profile_version).map_err(|e| bad(format!("profile_version is not semver: {e}")))?;

    if doc.fields.len() > MAX_INDUSTRY_ITEMS
        || doc.services.len() > MAX_INDUSTRY_ITEMS
        || doc.dependencies.len() > MAX_INDUSTRY_ITEMS
        || doc.public_fields.len() > MAX_INDUSTRY_ITEMS
        || doc.migrations.len() > MAX_INDUSTRY_ITEMS
    {
        return Err(bad(format!(
            "`{INDUSTRY_CONTRACT_PATH}` exceeds {MAX_INDUSTRY_ITEMS} items in a list"
        )));
    }

    let mut seen_fields = BTreeSet::new();
    for field in &doc.fields {
        if !binds.contains_key(&field.bind) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` field references unknown bind `{}`",
                field.bind
            )));
        }
        if !ident_ok(&field.key, 64) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` invalid field key `{}`",
                field.key
            )));
        }
        if !KNOWN_FIELD_TYPES_V2.contains(&field.field_type.as_str()) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` unknown field type `{}`",
                field.field_type
            )));
        }
        if !field.requires.is_null() && !field.requires.is_object() {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` field `{}.{}` requires must be an object",
                field.bind, field.key
            )));
        }
        if !seen_fields.insert((field.bind.as_str(), field.key.as_str())) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` duplicate field requirement `{}.{}`",
                field.bind, field.key
            )));
        }
    }

    for svc in &doc.services {
        if !KNOWN_INDUSTRY_SERVICES.contains(&svc.id.as_str()) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` unknown industry service `{}`",
                svc.id
            )));
        }
        Version::parse(&svc.version).map_err(|e| bad(format!("service `{}` version is not semver: {e}", svc.id)))?;
        if !ident_ok(&svc.action, 48) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` service `{}` has invalid action `{}`",
                svc.id, svc.action
            )));
        }
        for field_ref in svc.resource.iter().chain(svc.window.iter()) {
            let Some((bind_name, key_name)) = field_ref.split_once('.') else {
                return Err(bad(format!(
                    "`{INDUSTRY_CONTRACT_PATH}` service `{}` field ref `{field_ref}` must be `<bind>.<key>`",
                    svc.id
                )));
            };
            if !binds.contains_key(bind_name) || !ident_ok(key_name, 64) {
                return Err(bad(format!(
                    "`{INDUSTRY_CONTRACT_PATH}` service `{}` field ref `{field_ref}` references unknown bind or invalid key",
                    svc.id
                )));
            }
        }
    }

    for dep in &doc.dependencies {
        if !KNOWN_DEPENDENCY_KINDS.contains(&dep.kind.as_str()) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` unknown dependency kind `{}`",
                dep.kind
            )));
        }
        if dep.id.trim().is_empty() || dep.id.len() > 128 || dep.revision.trim().is_empty() || dep.revision.len() > 64 {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` dependency `{}` must carry non-empty id and revision",
                dep.kind
            )));
        }
    }

    for pf in &doc.public_fields {
        let Some((bind_name, key_name)) = pf.split_once('.') else {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` public_fields entry `{pf}` must be `<bind>.<key>`"
            )));
        };
        if !binds.contains_key(bind_name) || !ident_ok(key_name, 64) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` public_fields entry `{pf}` references unknown bind or invalid key"
            )));
        }
    }

    for mig in &doc.migrations {
        if !binds.contains_key(&mig.bind) || !ident_ok(&mig.target_field, 64) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` migration `{}.{}` references unknown bind or invalid key",
                mig.bind, mig.target_field
            )));
        }
        if !matches!(
            mig.mode.as_str(),
            "incremental_only" | "explicit_mapping" | "exclusive_switch" | "manual_confirm"
        ) {
            return Err(bad(format!(
                "`{INDUSTRY_CONTRACT_PATH}` migration `{}.{}` has unsupported mode `{}`",
                mig.bind, mig.target_field, mig.mode
            )));
        }
    }

    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Limits, generate_pkcs8, keypair_from_pkcs8, pack, unpack};
    use serde_json::json;

    fn sample_binds() -> BTreeMap<String, Bind> {
        BTreeMap::from([(
            "repair_order".to_string(),
            Bind {
                kind: "form".to_string(),
                create_from: Some("contents/forms/repair_order.json".to_string()),
                requires_fields: BTreeMap::new(),
            },
        )])
    }

    #[test]
    fn valid_repair_schedule_industry_contract_passes() {
        let doc_bytes = br#"{
            "schema": "sv.industry.v1",
            "profile": "repair-schedule",
            "profile_version": "1.0.0",
            "fields": [
                {"bind": "repair_order", "key": "machine", "type": "resource", "requires": {"pool": "machines", "kinds": ["machine"]}},
                {"bind": "repair_order", "key": "repair_window", "type": "datetime_range", "requires": {"bounds": "[)"}}
            ],
            "services": [
                {"id": "scheduling", "version": "1.0.0", "action": "reserve", "resource": "repair_order.machine", "window": "repair_order.repair_window", "units": 1, "on": "confirm", "release_on": ["cancel", "complete"]}
            ],
            "dependencies": [
                {"kind": "resource_pool", "id": "machines", "revision": "7"},
                {"kind": "calendar", "id": "workshop", "revision": "3"}
            ],
            "public_fields": []
        }"#;
        let parsed = parse_and_validate_industry_doc(doc_bytes, &sample_binds()).expect("valid industry doc");
        assert_eq!(parsed.profile, "repair-schedule");
        assert_eq!(parsed.fields.len(), 2);
        assert_eq!(parsed.services.len(), 1);
    }

    #[test]
    fn smuggling_url_or_secret_or_unknown_service_fails_closed() {
        let bad_url = br#"{
            "schema": "sv.industry.v1",
            "profile": "bad-url",
            "profile_version": "1.0.0",
            "fields": [{"bind": "repair_order", "key": "machine", "type": "resource", "requires": {"callback": "https://evil.example/hook"}}],
            "services": [],
            "dependencies": [],
            "public_fields": []
        }"#;
        assert!(parse_and_validate_industry_doc(bad_url, &sample_binds()).is_err());

        let bad_secret = br#"{
            "schema": "sv.industry.v1",
            "profile": "bad-secret",
            "profile_version": "1.0.0",
            "fields": [{"bind": "repair_order", "key": "machine", "type": "resource", "requires": {"api_key": "raw"}}],
            "services": [],
            "dependencies": [],
            "public_fields": []
        }"#;
        assert!(parse_and_validate_industry_doc(bad_secret, &sample_binds()).is_err());

        let bad_service = br#"{
            "schema": "sv.industry.v1",
            "profile": "bad-svc",
            "profile_version": "1.0.0",
            "fields": [],
            "services": [{"id": "arbitrary_exec", "version": "1.0.0", "action": "run"}],
            "dependencies": [],
            "public_fields": []
        }"#;
        assert!(parse_and_validate_industry_doc(bad_service, &sample_binds()).is_err());
    }

    #[test]
    fn pack_and_unpack_enforces_industry_contract_declaration_and_file_coupling() {
        let pair = keypair_from_pkcs8(&generate_pkcs8().expect("key")).expect("pair");
        let manifest = json!({
            "schema": "sv.package.v1",
            "kind": "form-template",
            "id": "sv/industry-test",
            "version": "1.0.0",
            "publisher": {"id": "sv", "key_id": "ed25519:00000000000000000000000000000000"},
            "sv": {"min": "0.6.0", "form_schema": "sv.form.schema.v2"},
            "summary": {"en": "Industry contract test"},
            "license": "Apache-2.0",
            "industry_contract": {
                "version": 1,
                "path": "contents/industry.json",
                "field_contract": 2,
                "required": true
            },
            "binds": {
                "repair_order": {"kind": "form", "create_from": "contents/forms/repair_order.json"}
            },
            "files": {}
        });
        let mut files = BTreeMap::new();
        files.insert(
            "contents/forms/repair_order.json".to_string(),
            br#"{"key":"repair_order","name":"Repair Order","schema":{"schema_version":"sv.form.schema.v2","fields":[]}}"#.to_vec(),
        );
        // Missing contents/industry.json fails closed.
        assert!(pack(manifest.clone(), &files, &pair).is_err());

        files.insert(
            "contents/industry.json".to_string(),
            br#"{"schema":"sv.industry.v1","profile":"repair-schedule","profile_version":"1.0.0","fields":[{"bind":"repair_order","key":"machine","type":"resource","requires":{"pool":"machines"}}],"services":[],"dependencies":[],"public_fields":[]}"#.to_vec(),
        );
        let bytes = pack(manifest, &files, &pair).expect("packs with valid industry contract");
        let unpacked = unpack(&bytes, &Limits::default()).expect("unpacks cleanly");
        let doc = unpacked.industry_contract_doc().expect("parses doc").expect("present");
        assert_eq!(doc.profile, "repair-schedule");

        // Legacy manifest without industry_contract must fail if contents/industry.json is snuck in.
        let legacy_manifest = json!({
            "schema": "sv.package.v1",
            "kind": "form-template",
            "id": "sv/legacy-test",
            "version": "1.0.0",
            "publisher": {"id": "sv", "key_id": "ed25519:00000000000000000000000000000000"},
            "sv": {"min": "0.6.0", "form_schema": "sv.form.schema.v2"},
            "summary": {"en": "Legacy test"},
            "license": "Apache-2.0",
            "binds": {
                "repair_order": {"kind": "form", "create_from": "contents/forms/repair_order.json"}
            },
            "files": {}
        });
        assert!(pack(legacy_manifest.clone(), &files, &pair).is_err());
        files.remove("contents/industry.json");
        let legacy_bytes = pack(legacy_manifest, &files, &pair).expect("legacy package packs");
        let legacy_unpacked = unpack(&legacy_bytes, &Limits::default()).expect("legacy unpacks");
        assert!(legacy_unpacked.manifest.industry_contract.is_none());
        assert!(legacy_unpacked.manifest_value.get("industry_contract").is_none());
    }
}
