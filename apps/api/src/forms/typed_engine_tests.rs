//! Unit and negative-control tests for Batch 2 (`B01–B12`) form engine invariants:
//! - Cross-field DAG cycle detection (`schema_cycle`)
//! - Exact typed formula calculations & dimension/currency mismatch refusal
//! - Canonical unique constraint allow/deny rules for v2 extended types
//! - `format=typed_json` export roundtrip flag & `input`/`snapshot` separation
//! - `client_upgrade_required` contract enforcement and frozen FX snapshot immutability

use std::collections::BTreeSet;

use serde_json::json;
use uuid::Uuid;

use crate::forms::{
    calculation::evaluate_calculated_values,
    record_export::{build_typed_json_export, export_display_value, export_records_format},
    relation_v2::unique::check_config as check_unique_config,
    rules::check_schema,
    types::catalog_ctx::ScopedCatalogResolver,
    values::{ensure_contract_compatible, normalize_record_values_report_with_resolver},
};

#[test]
fn dag_detects_cyclic_formula_and_condition_dependencies() {
    let cyclic = json!({
        "version": "sv.form.schema.v2",
        "fields": [
            {
                "field_id": "fld_alpha01",
                "key": "alpha",
                "type": "number",
                "formula": {"op": "add", "args": ["beta", "1"]}
            },
            {
                "field_id": "fld_beta001",
                "key": "beta",
                "type": "number",
                "formula": {"op": "add", "args": ["alpha", "1"]}
            }
        ]
    });
    let report = check_schema(&cyclic, None);
    assert!(
        report.errors.iter().any(|e| e.code == "schema_cycle"),
        "expected schema_cycle error, got: {:?}",
        report.errors
    );

    // Negative control: acyclic chain must pass without schema_cycle!
    let acyclic = json!({
        "version": "sv.form.schema.v2",
        "fields": [
            {"field_id": "fld_base001", "key": "base", "type": "number"},
            {
                "field_id": "fld_derived",
                "key": "derived",
                "type": "number",
                "formula": {"op": "multiply", "args": ["base", "2"]}
            }
        ]
    });
    let ok_report = check_schema(&acyclic, None);
    assert!(
        !ok_report.errors.iter().any(|e| e.code == "schema_cycle"),
        "acyclic schema must not report schema_cycle: {:?}",
        ok_report.errors
    );
}

#[test]
fn typed_formulas_enforce_dimension_and_currency_isolation() {
    let schema = json!({
        "version": "sv.form.schema.v2",
        "fields": [
            {"field_id": "fld_qty_a1", "key": "a", "type": "number"},
            {"field_id": "fld_qty_b1", "key": "b", "type": "number"},
            {
                "field_id": "fld_sum_ab",
                "key": "total",
                "type": "number",
                "formula": {"op": "add", "args": ["a", "b"]}
            }
        ]
    });

    // Same base unit (g + g) sums exact base decimals: 1250 + 500 = 1750.
    let same_unit = evaluate_calculated_values(
        &schema,
        json!({
            "a": {"type": "quantity", "v": 1, "decimal": "1.25", "unit": "kg", "base_decimal": "1250.000", "base_unit": "g"},
            "b": {"type": "quantity", "v": 1, "decimal": "500", "unit": "g", "base_decimal": "500.000", "base_unit": "g"}
        }),
    )
    .expect("same-dimension sum must succeed");
    assert_eq!(same_unit["total"], "1750.00000000");

    // Negative control: adding mass (g) + volume (mL) MUST fail with unit_dimension_mismatch!
    let diff_dim = evaluate_calculated_values(
        &schema,
        json!({
            "a": {"type": "quantity", "v": 1, "decimal": "1", "unit": "kg", "base_decimal": "1000", "base_unit": "g"},
            "b": {"type": "quantity", "v": 1, "decimal": "1", "unit": "L", "base_decimal": "1000", "base_unit": "mL"}
        }),
    );
    assert!(
        diff_dim.is_err_and(|msg| msg.contains("unit_dimension_mismatch")),
        "cross-dimension addition must fail"
    );

    // Negative control: adding different base_currencies (GEL + USD) MUST fail with currency_mismatch!
    let diff_cur = evaluate_calculated_values(
        &schema,
        json!({
            "a": {"type": "multi_currency", "v": 1, "base_currency": "GEL", "base_decimal": "27.03"},
            "b": {"type": "multi_currency", "v": 1, "base_currency": "USD", "base_decimal": "10.00"}
        }),
    );
    assert!(
        diff_cur.is_err_and(|msg| msg.contains("currency_mismatch")),
        "cross-currency addition must fail"
    );
}

#[test]
fn unique_constraints_allow_identity_v2_types_and_refuse_other_9() {
    for allowed in ["coded_value", "resource", "external_reference"] {
        let s = json!({
            "fields": [{"field_id": "fld_ident01", "key": "ident", "type": allowed}],
            "unique": [{"fields": ["ident"], "on_conflict": "refuse"}]
        });
        assert!(
            check_unique_config(&s).is_ok(),
            "{allowed} should be permitted in unique constraints"
        );
    }
    for forbidden in [
        "quantity",
        "date_range",
        "datetime_range",
        "duration",
        "numeric_range",
        "percentage",
        "multi_currency",
        "tree_select",
        "geometry",
    ] {
        let s = json!({
            "fields": [{"field_id": "fld_forbid1", "key": "forbid", "type": forbidden}],
            "unique": [{"fields": ["forbid"], "on_conflict": "refuse"}]
        });
        assert!(
            check_unique_config(&s).is_err(),
            "{forbidden} MUST be rejected in unique constraints"
        );
    }
}

#[test]
fn typed_json_export_separates_input_from_snapshot_and_sets_roundtrip_honestly() {
    assert_eq!(export_records_format(Some("typed_json")).unwrap(), "typed_json");

    let schema = json!({
        "version": "sv.form.schema.v2",
        "fields": [
            {"field_id": "fld_mass001", "key": "mass", "type": "quantity"},
            {"field_id": "fld_exp0001", "key": "expense", "type": "multi_currency"}
        ]
    });
    let rec_id = Uuid::new_v4();
    let stored = json!({
        "mass": {"type": "quantity", "v": 1, "decimal": "1.25", "unit": "kg", "base_decimal": "1250.000", "base_unit": "g", "unit_set": "mass@1"},
        "expense": {
            "type": "multi_currency", "v": 1, "decimal": "10.01", "currency": "USD",
            "posted_at": "2026-12-20T12:00:00Z", "quote_id": "q17",
            "base_currency": "GEL", "base_decimal": "27.03", "rate": "2.700000000000"
        }
    });
    let allowed: BTreeSet<String> = ["mass", "expense"].into_iter().map(str::to_string).collect();

    let full = build_typed_json_export(
        Uuid::new_v4(),
        3,
        &schema,
        "view",
        false,
        false,
        &allowed,
        &[(rec_id, stored.clone())],
    );
    assert_eq!(full["contract"], 2);
    assert_eq!(full["roundtrip"], true);
    let row = &full["rows"][0];
    assert_eq!(row["input"]["mass"], json!({"decimal": "1.25", "unit": "kg"}));
    assert_eq!(row["snapshot"]["mass"]["base_decimal"], "1250.000");
    assert_eq!(row["input"]["expense"]["quote_id"], "q17");
    assert_eq!(row["snapshot"]["expense"]["base_decimal"], "27.03");
    assert!(row["input"]["expense"].get("base_decimal").is_none());

    // Negative control: truncated or redacted export MUST mark roundtrip=false!
    let truncated = build_typed_json_export(
        Uuid::new_v4(),
        3,
        &schema,
        "view",
        true,
        false,
        &allowed,
        &[(rec_id, stored.clone())],
    );
    assert_eq!(truncated["roundtrip"], false);
    let redacted = build_typed_json_export(
        Uuid::new_v4(),
        3,
        &schema,
        "view",
        false,
        true,
        &allowed,
        &[(rec_id, stored.clone())],
    );
    assert_eq!(redacted["roundtrip"], false);

    // Display formatting for CSV includes unit and currency explicitly.
    assert_eq!(export_display_value(&stored["mass"]), "1.25 kg");
    assert_eq!(export_display_value(&stored["expense"]), "10.01 USD (27.03 GEL)");
}

#[test]
fn contract_compatibility_and_frozen_fx_snapshot_preservation() {
    let v2_schema = json!({
        "version": "sv.form.schema.v2",
        "fields": [
            {"field_id": "fld_note001", "key": "note", "type": "text"},
            {
                "field_id": "fld_exp0001",
                "key": "expense",
                "type": "multi_currency",
                "multi_currency": {
                    "v": 1,
                    "currencies": ["USD", "GEL"],
                    "base_currency": "GEL",
                    "rate_policy": "posted_at",
                    "allow_negative": false
                }
            }
        ]
    });

    // Unnegotiated contract=1 client MUST be refused with client_upgrade_required.
    let err = ensure_contract_compatible(&v2_schema, 1).unwrap_err();
    assert!(matches!(
        err,
        crate::error::ApiError::Coded {
            code: "client_upgrade_required",
            ..
        }
    ));
    assert!(ensure_contract_compatible(&v2_schema, 2).is_ok());

    // Updating an unrelated field (`note`) preserves the frozen `expense` FX snapshot even when
    // the resolver has NO active quote anymore (expired/changed FX cannot mutate historical rows!).
    let existing = json!({
        "note": "old",
        "expense": {
            "type": "multi_currency", "v": 1, "decimal": "10.01", "currency": "USD",
            "posted_at": "2026-12-20T12:00:00Z", "quote_id": "q17",
            "base_currency": "GEL", "base_decimal": "27.03", "rate": "2.700000000000",
            "direction": "USD/GEL", "source": "fixture", "effective_at": "2026-12-20T00:00:00Z", "rounding": "half_up"
        }
    });
    let empty_resolver = ScopedCatalogResolver::default();
    let updated = normalize_record_values_report_with_resolver(
        &v2_schema,
        json!({"note": "updated"}),
        Some(&existing),
        &empty_resolver,
    )
    .expect("unrelated field update must preserve frozen FX snapshot");
    assert_eq!(updated.values["note"], "updated");
    assert_eq!(updated.values["expense"]["base_decimal"], "27.03");
    assert_eq!(updated.values["expense"]["rate"], "2.700000000000");
}
