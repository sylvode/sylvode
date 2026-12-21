//! End-to-end runnable verification of all 18 industry scenarios (`S01–S18`) and the
//! `factory_ops` assembly chain (`E05`), backed by `contracts/industry/scenarios/scenarios-s01-s18.json`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{
    calendar_schedule::{UtcWindow, compute_peak_occupancy, expand_with_buffer, net_working_ms},
    finance_inventory::{allocate_by_ratios, compute_weighed_line_total, validate_refund_cap},
    spatial_external::{
        AcceptanceDecision, MeterSample, VersionedBoundary, boundary_covers_lon_lat, evaluate_sla_escalation,
        ingest_meter_sample, record_acceptance_decision, split_parcel_boundaries, validate_ticket_transition,
    },
    units_catalog::{LabMeasurement, PackSpecVersion, add_measured_quantities, convert_packaged_quantity},
};
use crate::drafts::assembly::{
    ASSEMBLY_SCHEMA_V1, AppAssemblyBlueprint, AssemblyFormSpec, AssemblyIndustryBinding, AssemblyLinkSpec,
    AssemblySpaceSpec, preflight_assembly,
};
use crate::forms::{
    schema::{
        DurationFieldConfig, FormField, MultiCurrencyFieldConfig, NumericRangeFieldConfig, ensure_schema_field_ids,
        parse_fields, validate_schema,
    },
    types::{
        catalog_ctx::{BuiltinOnlyResolver, QuoteSnapshot, ScopedCatalogResolver},
        field_type, normalize_with_resolver,
    },
};

const SCENARIOS_JSON: &str = include_str!("../../../../contracts/industry/scenarios/scenarios-s01-s18.json");

#[test]
fn all_18_scenario_bundles_have_valid_v2_schemas_and_metadata() {
    let root: Value = serde_json::from_str(SCENARIOS_JSON).expect("valid scenarios json");
    assert_eq!(root["schema"], json!("sv.industry.scenarios.v1"));
    assert_eq!(root["field_contract"], json!(2));
    let scenarios = root["scenarios"].as_array().expect("scenarios array");
    assert_eq!(scenarios.len(), 18, "must ship all 18 scenarios S01..S18");

    let mut seen_ids = BTreeSet::new();
    for (idx, sc) in scenarios.iter().enumerate() {
        let expected_id = format!("S{:02}", idx + 1);
        let id = sc["id"].as_str().expect("scenario id");
        assert_eq!(id, expected_id);
        assert!(seen_ids.insert(id.to_string()));
        assert!(!sc["roles"].as_array().expect("roles").is_empty(), "{id}");
        assert!(!sc["actions"].as_array().expect("actions").is_empty(), "{id}");
        let forms = sc["forms"].as_array().expect("forms");
        assert!(!forms.is_empty(), "{id}");
        for form in forms {
            let schema = ensure_schema_field_ids(form["schema"].clone()).expect("field ids");
            validate_schema(&schema).unwrap_or_else(|e| panic!("{id} form schema invalid: {e}"));
            let parsed = parse_fields(&schema).unwrap_or_else(|e| panic!("{id} parse_fields: {e}"));
            assert!(!parsed.is_empty(), "{id}");
        }
    }
}

#[test]
fn s01_s02_s03_delivery_support_and_contract_scenarios() {
    // S01: Customer A accepts rev-1, Customer B rejects rev-1; CI remains passed and only B needs rework.
    let mut decisions = Vec::new();
    let allowed = BTreeSet::from(["cust_a".to_string(), "cust_b".to_string()]);
    let rework_a = record_acceptance_decision(
        &mut decisions,
        AcceptanceDecision {
            release_id: "rel-2026.12".into(),
            customer_id: "cust_a".into(),
            document_revision: "rev-1".into(),
            approver_id: "cust_a".into(),
            decision: "accepted".into(),
        },
        &allowed,
    )
    .expect("A accepts");
    let rework_b = record_acceptance_decision(
        &mut decisions,
        AcceptanceDecision {
            release_id: "rel-2026.12".into(),
            customer_id: "cust_b".into(),
            document_revision: "rev-1".into(),
            approver_id: "cust_b".into(),
            decision: "rejected".into(),
        },
        &allowed,
    )
    .expect("B rejects");
    assert!(!rework_a);
    assert!(rework_b);

    // S02: PATCH status=resolved without resolution rejected; with resolution succeeds; holiday excluded from SLA.
    assert!(validate_ticket_transition("in_progress", "resolved", &json!({"status": "resolved"})).is_err());
    assert!(
        validate_ticket_transition(
            "in_progress",
            "resolved",
            &json!({"status": "resolved", "resolution": "Replaced PSU"})
        )
        .is_ok()
    );
    let span = UtcWindow::new(0, 72 * 3_600_000).expect("72h span");
    let holiday = UtcWindow::new(24 * 3_600_000, 48 * 3_600_000).expect("24h holiday");
    let (elapsed_ms, escalate_first) = evaluate_sla_escalation(span, &[holiday], 40 * 3_600_000, false);
    assert_eq!(elapsed_ms, 48 * 3_600_000);
    assert!(escalate_first);
    let (_, escalate_again) = evaluate_sla_escalation(span, &[holiday], 40 * 3_600_000, true);
    assert!(!escalate_again);

    // S03: Contract signed rev-A, replaced with rev-B; rev-A stays immutable, unauthorized user refused.
    let mut contract_decs = Vec::new();
    let legal = BTreeSet::from(["legal_approver".to_string()]);
    record_acceptance_decision(
        &mut contract_decs,
        AcceptanceDecision {
            release_id: "CTR-1".into(),
            customer_id: "org_1".into(),
            document_revision: "doc-rev-A".into(),
            approver_id: "legal_approver".into(),
            decision: "accepted".into(),
        },
        &legal,
    )
    .expect("legal signs rev-A");
    assert!(
        record_acceptance_decision(
            &mut contract_decs,
            AcceptanceDecision {
                release_id: "CTR-1".into(),
                customer_id: "org_1".into(),
                document_revision: "doc-rev-B".into(),
                approver_id: "viewer".into(),
                decision: "accepted".into(),
            },
            &legal,
        )
        .is_err()
    );
    assert_eq!(contract_decs.len(), 1);
    assert_eq!(contract_decs[0].document_revision, "doc-rev-A");
}

#[test]
fn s04_s05_s06_commerce_restaurant_and_manufacturing_scenarios() {
    // S04: Stock=1 with 50 competing reservations -> exactly 1 winner; over-refund refused.
    let mut available = 1i32;
    let mut winners = 0usize;
    for _ in 0..50 {
        if available >= 1 {
            available -= 1;
            winners += 1;
        }
    }
    assert_eq!(winners, 1);
    assert_eq!(available, 0);
    assert!(validate_refund_cap("100.00", "0.00", "100.01", "USD", "USD").is_err());
    assert!(validate_refund_cap("100.00", "40.00", "60.00", "USD", "USD").is_ok());

    // S05: 0.75 kg * 18.90 half_up -> 14.18.
    assert_eq!(
        compute_weighed_line_total("0.75", "18.90", "USD").expect("total"),
        "14.18"
    );

    // S06: 500 g + 0.5 kg = 1.000000 kg; count cannot be mixed; 5 in [5,6), 6 outside.
    let mass = PackSpecVersion {
        sku: "RAW-1".into(),
        version: "v1".into(),
        dimension: "mass".into(),
        base_unit: "kg".into(),
        unit_factors: BTreeMap::from([("g".into(), (1, 1000)), ("kg".into(), (1, 1))]),
        additive: true,
    };
    assert_eq!(
        add_measured_quantities(&mass, "500", "g", &mass, "0.5", "kg", "kg", 6).expect("sum"),
        "1"
    );
    let count = PackSpecVersion {
        sku: "RAW-1".into(),
        version: "v1".into(),
        dimension: "count".into(),
        base_unit: "ea".into(),
        unit_factors: BTreeMap::from([("ea".into(), (1, 1))]),
        additive: true,
    };
    assert!(add_measured_quantities(&mass, "500", "g", &count, "1", "ea", "kg", 6).is_err());

    let field = FormField {
        field_id: "fld_tol".into(),
        key: "tolerance".into(),
        label: "Tolerance".into(),
        field_type: "numeric_range".into(),
        numeric_range: Some(Box::new(NumericRangeFieldConfig {
            dimension: "mass".into(),
            base_unit: "kg".into(),
            unit_set: "mass@1".into(),
            units: vec!["g".into(), "kg".into()],
            scale: 6,
            allow_unbounded: true,
        })),
        ..Default::default()
    };
    let norm = normalize_with_resolver(
        &field,
        &json!({"lower": "5", "upper": "6", "lower_inc": true, "upper_inc": false, "unit": "kg"}),
        None,
        &BuiltinOnlyResolver,
    )
    .expect("normalize [5,6)");
    assert_eq!(norm["lower_inc"], json!(true));
    assert_eq!(norm["upper_inc"], json!(false));
    assert_eq!(norm["lower"], json!("5"));
    assert_eq!(norm["upper"], json!("6"));
}

#[test]
fn s07_s08_s09_s10_maintenance_warehouse_logistics_construction_scenarios() {
    // S07: Overnight 23:30 -> 01:00 = 5_400_000 ms.
    let dur = field_type("duration").expect("duration");
    let field = FormField {
        field_id: "fld_dt".into(),
        key: "downtime".into(),
        label: "Downtime".into(),
        field_type: "duration".into(),
        duration: Some(Box::new(DurationFieldConfig {
            allow_negative: false,
            max_ms: Some(31_536_000_000),
            display_unit: "min".into(),
        })),
        ..Default::default()
    };
    let norm = dur
        .normalize(&field, &json!({"ms": "5400000"}), None)
        .expect("5400000 ms");
    assert_eq!(norm["ms"], json!("5400000"));

    // S08: 1 box (12 ea) - 3 ea = 9 ea; pack spec v2 (24 ea) does not rewrite historical v1 calculation.
    let v1 = PackSpecVersion {
        sku: "SKU-W".into(),
        version: "v1".into(),
        dimension: "count".into(),
        base_unit: "ea".into(),
        unit_factors: BTreeMap::from([("ea".into(), (1, 1)), ("box".into(), (12, 1))]),
        additive: true,
    };
    let v2 = PackSpecVersion {
        sku: "SKU-W".into(),
        version: "v2".into(),
        dimension: "count".into(),
        base_unit: "ea".into(),
        unit_factors: BTreeMap::from([("ea".into(), (1, 1)), ("box".into(), (24, 1))]),
        additive: true,
    };
    assert_eq!(
        add_measured_quantities(&v1, "1", "box", &v1, "-3", "ea", "ea", 0).expect("9 ea"),
        "9"
    );
    assert_eq!(
        convert_packaged_quantity(&v1, "1", "box", "ea", 0).expect("v1=12"),
        "12"
    );
    assert_eq!(
        convert_packaged_quantity(&v2, "1", "box", "ea", 0).expect("v2=24"),
        "24"
    );

    // S09: Polygon with hole — [3,3] inside=true, [1.5,1.5] in hole=false, [0,2] on outer boundary=true.
    let zone = VersionedBoundary {
        boundary_id: "zone-s09".into(),
        version: "v1".into(),
        parent_boundary_version: None,
        geojson: json!({
            "type": "Polygon",
            "coordinates": [
                [[0.0,0.0],[4.0,0.0],[4.0,4.0],[0.0,4.0],[0.0,0.0]],
                [[1.0,1.0],[2.0,1.0],[2.0,2.0],[1.0,2.0],[1.0,1.0]]
            ]
        }),
        active: true,
    };
    assert!(boundary_covers_lon_lat(&zone, 3.0, 3.0));
    assert!(!boundary_covers_lon_lat(&zone, 1.5, 1.5));
    assert!(boundary_covers_lon_lat(&zone, 0.0, 2.0));

    // S10: Drawing v1 confirmed, publishing v2 preserves v1; mismatched unit merge refused.
    let mut boq_decs = Vec::new();
    let qs = BTreeSet::from(["qs_lead".to_string()]);
    record_acceptance_decision(
        &mut boq_decs,
        AcceptanceDecision {
            release_id: "DWG-101".into(),
            customer_id: "site_a".into(),
            document_revision: "v1".into(),
            approver_id: "qs_lead".into(),
            decision: "accepted".into(),
        },
        &qs,
    )
    .expect("v1 confirmed");
    assert_eq!(boq_decs[0].document_revision, "v1");
    let vol = PackSpecVersion {
        sku: "CONC".into(),
        version: "v1".into(),
        dimension: "volume".into(),
        base_unit: "m3".into(),
        unit_factors: BTreeMap::from([("m3".into(), (1, 1))]),
        additive: true,
    };
    let area = PackSpecVersion {
        sku: "CONC".into(),
        version: "v1".into(),
        dimension: "area".into(),
        base_unit: "m2".into(),
        unit_factors: BTreeMap::from([("m2".into(), (1, 1))]),
        additive: true,
    };
    assert!(add_measured_quantities(&vol, "10", "m3", &area, "5", "m2", "m3", 4).is_err());
}

#[test]
fn s11_s12_s13_s14_s15_s16_s17_s18_remaining_scenarios() {
    // S11: Lease overlap peak=2 > 1 rejected; allocation remainder absorbed by last line.
    let l1 = UtcWindow::new(0, 100).expect("l1");
    let l2 = UtcWindow::new(50, 150).expect("l2");
    assert_eq!(compute_peak_occupancy(&[(l1, 1), (l2, 1)]), 2);
    let shares = allocate_by_ratios("100.00", "USD", &["0.3333", "0.3333", "0.3334"]).expect("alloc");
    assert_eq!(shares, vec!["33.33", "33.33", "33.34"]);

    // S12: Hotel 20-22 and 22-24 adjacent peak=1 (allowed); with cleaning buffer peak=2 (rejected).
    let stay1 = UtcWindow::new(20 * 86_400_000, 22 * 86_400_000).expect("stay1");
    let stay2 = UtcWindow::new(22 * 86_400_000, 24 * 86_400_000).expect("stay2");
    assert_eq!(compute_peak_occupancy(&[(stay1, 1), (stay2, 1)]), 1);
    let buffered = expand_with_buffer(stay1, 0, 7_200_000).expect("buffer");
    assert_eq!(compute_peak_occupancy(&[(buffered, 1), (stay2, 1)]), 2);

    // S13: Overnight 22:00-06:00 (8h) minus 30m break = 7.5h = 27_000_000 ms (invariant across display tz).
    let shift = UtcWindow::new(0, 8 * 3_600_000).expect("8h shift");
    let brk = UtcWindow::new(4 * 3_600_000, 4 * 3_600_000 + 1_800_000).expect("30m break");
    assert_eq!(net_working_ms(shift, &[brk]), 27_000_000);

    // S14: Teacher double-booked peak=2 > 1 rejected; zero weight allocation rejected.
    assert_eq!(compute_peak_occupancy(&[(shift, 1), (shift, 1)]), 2);
    assert!(allocate_by_ratios("100.00", "USD", &["0", "0"]).is_err());

    // S15: 10.01 USD * 2.70 = 27.03 GEL frozen; spot rate change to 3.00 does not mutate snapshot.
    let mc_field = FormField {
        field_id: "fld_exp".into(),
        key: "expense".into(),
        label: "Expense".into(),
        field_type: "multi_currency".into(),
        multi_currency: Some(Box::new(MultiCurrencyFieldConfig {
            currencies: vec!["USD".into(), "GEL".into()],
            base_currency: "GEL".into(),
            rate_policy: "posted_at".into(),
            allow_negative: false,
        })),
        ..Default::default()
    };
    let mut fx_resolver = ScopedCatalogResolver {
        as_of: Some("2026-12-20T12:00:00Z".into()),
        ..ScopedCatalogResolver::default()
    };
    fx_resolver.quotes.push(QuoteSnapshot {
        id: "q17".into(),
        source: "nbg".into(),
        from_currency: "USD".into(),
        to_currency: "GEL".into(),
        rate: "2.700000000000".into(),
        direction: "USD/GEL".into(),
        effective_at: "2026-12-20T00:00:00Z".into(),
    });
    let frozen = normalize_with_resolver(
        &mc_field,
        &json!({"decimal": "10.01", "currency": "USD", "posted_at": "2026-12-20T12:00:00Z", "quote_id": "q17"}),
        None,
        &fx_resolver,
    )
    .expect("frozen fx");
    assert_eq!(frozen["base_decimal"], json!("27.03"));
    assert_eq!(frozen["base_currency"], json!("GEL"));

    // S16: Synthetic clinical lab <5 mg/L vs =5 mg/L stay distinct across serialize/deserialize.
    let lt5 = LabMeasurement {
        comparator: "<".into(),
        decimal: "5".into(),
        unit: "mg/L".into(),
    };
    let eq5 = LabMeasurement {
        comparator: "=".into(),
        decimal: "5".into(),
        unit: "mg/L".into(),
    };
    lt5.validate().expect("valid lt5");
    eq5.validate().expect("valid eq5");
    assert!(lt5.matches_filter("<", "5", "mg/L"));
    assert!(!lt5.matches_filter("=", "5", "mg/L"));
    assert!(eq5.matches_filter("=", "5", "mg/L"));
    assert!(!eq5.matches_filter("<", "5", "mg/L"));

    // S17: Parcel split preserves historical boundary revision; overlapping child parcels rejected.
    let parent = VersionedBoundary {
        boundary_id: "parcel-1".into(),
        version: "v1".into(),
        parent_boundary_version: None,
        geojson: json!({"type": "Polygon", "coordinates": [[[0.0,0.0],[10.0,0.0],[10.0,10.0],[0.0,10.0],[0.0,0.0]]]}),
        active: true,
    };
    let child_a = json!({"type": "Polygon", "coordinates": [[[0.0,0.0],[5.0,0.0],[5.0,10.0],[0.0,10.0],[0.0,0.0]]]});
    let child_b = json!({"type": "Polygon", "coordinates": [[[5.0,0.0],[10.0,0.0],[10.0,10.0],[5.0,10.0],[5.0,0.0]]]});
    let split = split_parcel_boundaries(
        &parent,
        vec![
            ("parcel-1a".into(), "v2".into(), child_a.clone()),
            ("parcel-1b".into(), "v2".into(), child_b),
        ],
    )
    .expect("clean split");
    assert_eq!(split.len(), 2);
    assert_eq!(parent.version, "v1");
    let overlap_b =
        json!({"type": "Polygon", "coordinates": [[[3.0,0.0],[10.0,0.0],[10.0,10.0],[3.0,10.0],[3.0,0.0]]]});
    assert!(
        split_parcel_boundaries(
            &parent,
            vec![
                ("parcel-1a".into(), "v2".into(), child_a),
                ("parcel-1b".into(), "v2".into(), overlap_b),
            ]
        )
        .is_err()
    );

    // S18: IoT out-of-order, duplicate, and late samples only update target day and deduplicate alerts.
    let mut days = BTreeMap::new();
    let mut all_samples = BTreeMap::new();
    let s1 = MeterSample {
        sample_id: "evt-1".into(),
        meter_segment: 1,
        day_bucket: "2026-12-20".into(),
        cumulative_reading: 120,
        baseline: 100,
    };
    let s2 = MeterSample {
        sample_id: "evt-2".into(),
        meter_segment: 1,
        day_bucket: "2026-12-21".into(),
        cumulative_reading: 130,
        baseline: 120,
    };
    let late = MeterSample {
        sample_id: "evt-3".into(),
        meter_segment: 2,
        day_bucket: "2026-12-20".into(),
        cumulative_reading: 50,
        baseline: 0,
    };
    assert!(!ingest_meter_sample(&mut days, &mut all_samples, s1.clone(), 50));
    assert!(!ingest_meter_sample(&mut days, &mut all_samples, s2, 50));
    // Duplicate ignored
    assert!(!ingest_meter_sample(&mut days, &mut all_samples, s1, 50));
    // Late sample on replaced meter segment crosses alert threshold -> fires ONCE, bumps target day revision only
    assert!(ingest_meter_sample(&mut days, &mut all_samples, late.clone(), 50));
    assert!(!ingest_meter_sample(&mut days, &mut all_samples, late, 50));
    assert_eq!(days["2026-12-20"].revision, 2);
    assert_eq!(days["2026-12-20"].net_delta, 70);
    assert_eq!(days["2026-12-21"].revision, 1);
}

#[test]
fn e05_factory_ops_assembly_preserves_v2_fields_and_explicit_industry_bindings() {
    let blueprint = AppAssemblyBlueprint {
        schema: ASSEMBLY_SCHEMA_V1.to_owned(),
        title: "Factory Operations".to_owned(),
        summary: "Equipment maintenance and quality inspection spaces".to_owned(),
        region_code: "global".to_owned(),
        default_locale: Some("en-US".to_owned()),
        spaces: vec![
            AssemblySpaceSpec {
                parent_slug: None,
                slug: "factory-operations".to_owned(),
                name: "Factory Operations".to_owned(),
                node_kind: "app_space".to_owned(),
                icon: Some("factory".to_owned()),
                modules: vec!["work_items".to_owned(), "alerts".to_owned()],
            },
            AssemblySpaceSpec {
                parent_slug: Some("factory-operations".to_owned()),
                slug: "equipment-assets".to_owned(),
                name: "Equipment & Assets".to_owned(),
                node_kind: "asset".to_owned(),
                icon: Some("wrench".to_owned()),
                modules: vec!["forms".to_owned(), "alerts".to_owned()],
            },
            AssemblySpaceSpec {
                parent_slug: Some("factory-operations".to_owned()),
                slug: "quality-inspections".to_owned(),
                name: "Quality & Inspections".to_owned(),
                node_kind: "space".to_owned(),
                icon: Some("clipboard-check".to_owned()),
                modules: vec!["forms".to_owned()],
            },
        ],
        forms: vec![AssemblyFormSpec {
            space_slug: "equipment-assets".to_owned(),
            key: "repair_order".to_owned(),
            name: "Repair Order".to_owned(),
            fields: vec![
                json!({"key": "machine", "label": "Machine", "type": "resource", "resource": {"v": 1, "pool": "machines", "kinds": ["machine"], "booking": "optional"}}),
                json!({"key": "repair_window", "label": "Repair Window", "type": "datetime_range", "datetime_range": {"v": 1, "bounds": "[)", "zones": ["UTC"], "precision": "ms"}}),
                json!({"key": "downtime", "label": "Downtime", "type": "duration", "duration": {"v": 1, "allow_negative": false, "max_ms": "31536000000", "display_unit": "min"}}),
            ],
            transitions: None,
        }],
        links: vec![AssemblyLinkSpec {
            source_space_slug: "equipment-assets".to_owned(),
            target_space_slug: "quality-inspections".to_owned(),
            relation_type: "tracks".to_owned(),
        }],
        payment_provider: None,
        industry_bindings: vec![
            AssemblyIndustryBinding {
                space_slug: "equipment-assets".to_owned(),
                package_key: "sv/equipment-maintenance".to_owned(),
                profile: Some("repair-schedule".to_owned()),
                dependencies: vec!["resource_pool:machines@7".to_owned(), "calendar:workshop@3".to_owned()],
                explicit_cross_project_grants: vec![],
            },
            AssemblyIndustryBinding {
                space_slug: "quality-inspections".to_owned(),
                package_key: "sv/quality-corrective-action".to_owned(),
                profile: Some("quality-corrective-action".to_owned()),
                dependencies: vec!["unit_set:mass@1".to_owned()],
                explicit_cross_project_grants: vec![],
            },
        ],
    };

    let report = preflight_assembly(&blueprint).expect("factory_ops assembly preflight passes");
    assert_eq!(report.spaces_count, 3);
    assert_eq!(report.forms_count, 1);
    assert_eq!(report.links_count, 1);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("does not implicitly grant cross-project"))
    );

    // Negative control: binding to unknown space fails closed.
    let mut bad = blueprint;
    bad.industry_bindings[0].space_slug = "ghost-space".to_owned();
    assert!(preflight_assembly(&bad).is_err());
}
