//! Industry services D01 (Metrology & Packaging) and D02 (Dictionaries, Trees & Lab Data).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::str::FromStr;

use rust_decimal::Decimal;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::ApiError;

// ----- D01: Metrology & Packaging -------------------------------------------------------------

/// A versioned SKU packaging specification (e.g. `1 box = 12 ea` at revision `v1`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackSpecVersion {
    pub sku: String,
    pub version: String,
    pub dimension: String,
    pub base_unit: String,
    /// Unit -> `(numerator, denominator)` exact rational factor into `base_unit`.
    pub unit_factors: BTreeMap<String, (i128, i128)>,
    pub additive: bool,
}

/// Converts `decimal` in `from_unit` to `to_unit` using the exact versioned [`PackSpecVersion`].
///
/// Refuses cross-SKU, cross-dimension, unknown-unit, non-additive (e.g. temperature) additions,
/// and any conversion that loses precision at `target_scale`.
pub fn convert_packaged_quantity(
    spec: &PackSpecVersion,
    raw_decimal: &str,
    from_unit: &str,
    to_unit: &str,
    target_scale: u32,
) -> Result<String, ApiError> {
    if spec.dimension.eq_ignore_ascii_case("temperature") && !spec.additive {
        return Err(ApiError::bad_request_coded(
            "unit_dimension_mismatch",
            "non-additive temperature measurements cannot be linearly scaled",
        ));
    }
    let &(from_num, from_den) = spec
        .unit_factors
        .get(from_unit)
        .ok_or_else(|| ApiError::bad_request_coded("unit_unsupported", format!("unknown unit `{from_unit}`")))?;
    let &(to_num, to_den) = spec
        .unit_factors
        .get(to_unit)
        .ok_or_else(|| ApiError::bad_request_coded("unit_unsupported", format!("unknown unit `{to_unit}`")))?;
    if from_den <= 0 || to_den <= 0 || from_num <= 0 || to_num <= 0 {
        return Err(ApiError::bad_request_coded(
            "field_config_invalid",
            "unit rational factor must be strictly positive",
        ));
    }
    let val = Decimal::from_str(raw_decimal.trim())
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid decimal string"))?;
    let num = Decimal::from(from_num)
        .checked_mul(Decimal::from(to_den))
        .ok_or_else(|| ApiError::bad_request_coded("precision_loss", "rational overflow"))?;
    let den = Decimal::from(from_den)
        .checked_mul(Decimal::from(to_num))
        .ok_or_else(|| ApiError::bad_request_coded("precision_loss", "rational overflow"))?;
    let converted = val
        .checked_mul(num)
        .and_then(|v| v.checked_div(den))
        .ok_or_else(|| ApiError::bad_request_coded("precision_loss", "conversion overflow"))?;
    let rounded = converted.round_dp(target_scale);
    if rounded != converted {
        return Err(ApiError::bad_request_coded(
            "precision_loss",
            "unit conversion loses precision at target scale",
        ));
    }
    Ok(rounded.normalize().to_string())
}

/// Adds two quantities only if they belong to the same SKU/dimension and additive unit family.
pub fn add_measured_quantities(
    spec_a: &PackSpecVersion,
    val_a: &str,
    unit_a: &str,
    spec_b: &PackSpecVersion,
    val_b: &str,
    unit_b: &str,
    out_unit: &str,
    scale: u32,
) -> Result<String, ApiError> {
    if !spec_a.additive || !spec_b.additive {
        return Err(ApiError::bad_request_coded(
            "unit_dimension_mismatch",
            "non-additive quantities cannot be summed",
        ));
    }
    if spec_a.dimension != spec_b.dimension || spec_a.base_unit != spec_b.base_unit {
        return Err(ApiError::bad_request_coded(
            "unit_dimension_mismatch",
            "cannot add quantities of different dimensions",
        ));
    }
    if !spec_a.sku.is_empty() && !spec_b.sku.is_empty() && spec_a.sku != spec_b.sku {
        return Err(ApiError::bad_request_coded(
            "unit_dimension_mismatch",
            "cannot combine pack units across different SKUs",
        ));
    }
    let base_a = Decimal::from_str(&convert_packaged_quantity(
        spec_a,
        val_a,
        unit_a,
        &spec_a.base_unit,
        scale,
    )?)
    .map_err(|_| ApiError::Internal)?;
    let base_b = Decimal::from_str(&convert_packaged_quantity(
        spec_b,
        val_b,
        unit_b,
        &spec_b.base_unit,
        scale,
    )?)
    .map_err(|_| ApiError::Internal)?;
    let sum_base = base_a
        .checked_add(base_b)
        .ok_or_else(|| ApiError::bad_request_coded("precision_loss", "sum overflow"))?;
    convert_packaged_quantity(
        spec_a,
        &sum_base.normalize().to_string(),
        &spec_a.base_unit,
        out_unit,
        scale,
    )
}

// ----- D02: Dictionaries, Trees & Lab Comparator Data -----------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntryInput {
    pub code: String,
    #[serde(default)]
    pub parent_code: Option<String>,
    pub label: String,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default)]
    pub factor_num: Option<i64>,
    #[serde(default)]
    pub factor_den: Option<i64>,
    #[serde(default)]
    pub attributes: Value,
}

const fn default_true() -> bool {
    true
}

/// Validates a tree entry list for duplicates, orphan parents, and cycles, returning the full
/// `(node_code, ancestor_code, depth)` closure table.
pub fn validate_and_build_tree_closure(entries: &[CatalogEntryInput]) -> Result<Vec<(String, String, i32)>, ApiError> {
    let mut parent_of: HashMap<&str, Option<&str>> = HashMap::with_capacity(entries.len());
    for entry in entries {
        if entry.code.trim().is_empty() {
            return Err(ApiError::bad_request_coded(
                "catalog_invalid",
                "entry code must not be empty",
            ));
        }
        if parent_of
            .insert(entry.code.as_str(), entry.parent_code.as_deref())
            .is_some()
        {
            return Err(ApiError::bad_request_coded(
                "node_duplicate",
                format!("duplicate tree node `{}`", entry.code),
            ));
        }
    }
    for (code, parent) in &parent_of {
        if let Some(p) = parent
            && !parent_of.contains_key(p)
        {
            return Err(ApiError::bad_request_coded(
                "tree_orphan",
                format!("tree node `{code}` references missing parent `{p}`"),
            ));
        }
    }

    let mut closure = Vec::new();
    for entry in entries {
        let mut cursor = entry.code.as_str();
        let mut depth: i32 = 0;
        let mut visited: BTreeSet<&str> = BTreeSet::new();
        loop {
            if !visited.insert(cursor) {
                return Err(ApiError::bad_request_coded(
                    "tree_cycle",
                    format!("cycle detected at tree node `{cursor}`"),
                ));
            }
            closure.push((entry.code.clone(), cursor.to_string(), depth));
            match parent_of.get(cursor).copied().flatten() {
                Some(next) => {
                    cursor = next;
                    depth = depth
                        .checked_add(1)
                        .ok_or_else(|| ApiError::bad_request_coded("tree_cycle", "tree depth overflow"))?;
                }
                None => break,
            }
        }
    }
    Ok(closure)
}

/// Publishes an immutable catalog version (`unit_set`, `code_system`, `tree`, `calendar`) into PG.
#[allow(clippy::too_many_arguments)]
pub async fn publish_catalog_version(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Option<Uuid>,
    kind: &str,
    dataset_key: &str,
    version: &str,
    dimension: Option<&str>,
    base_unit: Option<&str>,
    entries: &[CatalogEntryInput],
    actor_id: Option<Uuid>,
) -> Result<Uuid, ApiError> {
    if !matches!(kind, "unit_set" | "code_system" | "tree" | "calendar") {
        return Err(ApiError::BadRequest(format!("unsupported catalog kind `{kind}`")));
    }
    let closure = if kind == "tree" {
        validate_and_build_tree_closure(entries)?
    } else {
        Vec::new()
    };

    let canonical = serde_jcs::to_string(&json!({
        "kind": kind,
        "dataset_key": dataset_key,
        "version": version,
        "entries": entries,
    }))
    .map_err(|_| ApiError::Internal)?;
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(canonical.as_bytes())));
    let cat_id = Uuid::new_v4();

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO industry_catalog_versions (
            id, workspace_id, project_id, kind, dataset_key, version,
            dimension, base_unit, status, digest, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'active', $9, $10)
        ",
        vec![
            cat_id.into(),
            workspace_id.into(),
            project_id.into(),
            kind.into(),
            dataset_key.into(),
            version.into(),
            dimension.map(str::to_string).into(),
            base_unit.map(str::to_string).into(),
            digest.into(),
            actor_id.into(),
        ],
    ))
    .await?;

    for entry in entries {
        let attrs = if entry.attributes.is_null() {
            json!({})
        } else {
            entry.attributes.clone()
        };
        tx.execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            INSERT INTO industry_catalog_entries (
                catalog_version_id, workspace_id, code, parent_code, label,
                active, factor_num, factor_den, attributes
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ",
            vec![
                cat_id.into(),
                workspace_id.into(),
                entry.code.clone().into(),
                entry.parent_code.clone().into(),
                entry.label.clone().into(),
                entry.active.into(),
                entry.factor_num.into(),
                entry.factor_den.into(),
                attrs.into(),
            ],
        ))
        .await?;
    }

    for (node, anc, depth) in closure {
        tx.execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            INSERT INTO industry_catalog_edges (catalog_version_id, workspace_id, node_code, ancestor_code, depth)
            VALUES ($1, $2, $3, $4, $5)
            ",
            vec![
                cat_id.into(),
                workspace_id.into(),
                node.into(),
                anc.into(),
                depth.into(),
            ],
        ))
        .await?;
    }

    Ok(cat_id)
}

/// Deprecates a code inside a catalog version while keeping historical rows readable.
pub async fn deprecate_catalog_code(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    catalog_version_id: Uuid,
    code: &str,
) -> Result<(), ApiError> {
    let res = tx
        .execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE industry_catalog_entries SET active = false, deprecated_at = now() \
             WHERE catalog_version_id = $1 AND workspace_id = $2 AND code = $3",
            vec![catalog_version_id.into(), workspace_id.into(), code.into()],
        ))
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound(format!("catalog entry `{code}` not found")));
    }
    Ok(())
}

/// Laboratory measurement value preserving explicit comparator semantics (`<5 mg/L` != `=5 mg/L`, `S16`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LabMeasurement {
    pub comparator: String,
    pub decimal: String,
    pub unit: String,
}

impl LabMeasurement {
    /// Parses and validates a lab measurement comparator (`=`, `<`, `<=`, `>`, `>=`).
    pub fn validate(&self) -> Result<(), ApiError> {
        if !matches!(self.comparator.as_str(), "=" | "<" | "<=" | ">" | ">=") {
            return Err(ApiError::bad_request_coded(
                "comparator_invalid",
                "lab comparator must be one of =, <, <=, >, >=",
            ));
        }
        Decimal::from_str(self.decimal.trim())
            .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid lab decimal"))?;
        if self.unit.trim().is_empty() {
            return Err(ApiError::bad_request_coded("unit_unsupported", "lab unit is required"));
        }
        Ok(())
    }

    /// Distinguishes exact equality (`=5`) from censored below-LOD (`<5`) deterministically.
    #[must_use]
    pub fn matches_filter(&self, comparator: &str, decimal: &str, unit: &str) -> bool {
        if self.unit != unit || self.comparator != comparator {
            return false;
        }
        match (Decimal::from_str(&self.decimal), Decimal::from_str(decimal)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}
