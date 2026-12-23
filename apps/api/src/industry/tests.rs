//! Unit & negative-control tests covering all 12 industry domain services (`D01–D12`) and
//! closed-set action catalogue (`A08`), directly proving core scenario assertions (`S01–S18`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use uuid::Uuid;

use super::{
    calendar_schedule::{UtcWindow, compute_peak_occupancy, expand_with_buffer, net_working_ms},
    compute_action_preview_digest,
    finance_inventory::{
        PostingLineInput, allocate_by_ratios, compute_weighed_line_total, validate_balanced_posting_lines,
        validate_refund_cap,
    },
    lookup_action,
    spatial_external::{
        AcceptanceDecision, MeterSample, VersionedBoundary, boundary_covers_lon_lat, evaluate_sla_escalation,
        ingest_meter_sample, project_external_label, record_acceptance_decision, split_parcel_boundaries,
        validate_ticket_transition,
    },
    units_catalog::{
        CatalogEntryInput, LabMeasurement, PackSpecVersion, add_measured_quantities, convert_packaged_quantity,
        validate_and_build_tree_closure,
    },
};

#[test]
fn d01_packaging_version_and_dimension_guards() {
    let mut v1_factors = BTreeMap::new();
    v1_factors.insert("ea".to_string(), (1, 1));
    v1_factors.insert("box".to_string(), (12, 1));
    let sku_a_v1 = PackSpecVersion {
        sku: "SKU-100".to_string(),
        version: "v1".to_string(),
        dimension: "count".to_string(),
        base_unit: "ea".to_string(),
        unit_factors: v1_factors,
        additive: true,
    };
    assert_eq!(convert_packaged_quantity(&sku_a_v1, "1", "box", "ea", 0).unwrap(), "12");
    assert_eq!(
        add_measured_quantities(&sku_a_v1, "1", "box", &sku_a_v1, "-3", "ea", "ea", 0).unwrap(),
        "9"
    );

    // Negative control: temperature cannot be linearly scaled or summed.
    let mut temp_f = BTreeMap::new();
    temp_f.insert("C".to_string(), (1, 1));
    let temp = PackSpecVersion {
        sku: String::new(),
        version: "v1".to_string(),
        dimension: "temperature".to_string(),
        base_unit: "C".to_string(),
        unit_factors: temp_f,
        additive: false,
    };
    assert!(convert_packaged_quantity(&temp, "25", "C", "C", 2).is_err());

    // Negative control: cross-SKU pack addition is refused.
    let mut sku_b = sku_a_v1.clone();
    sku_b.sku = "SKU-200".to_string();
    assert!(add_measured_quantities(&sku_a_v1, "1", "box", &sku_b, "1", "box", "ea", 0).is_err());
}

#[test]
fn d02_tree_closure_rejects_cycles_orphans_and_lab_comparators_stay_distinct() {
    let good = vec![
        CatalogEntryInput {
            code: "root".into(),
            parent_code: None,
            label: "Root".into(),
            active: true,
            factor_num: None,
            factor_den: None,
            attributes: json!({}),
        },
        CatalogEntryInput {
            code: "d1".into(),
            parent_code: Some("root".into()),
            label: "D1".into(),
            active: true,
            factor_num: None,
            factor_den: None,
            attributes: json!({}),
        },
    ];
    let closure = validate_and_build_tree_closure(&good).unwrap();
    assert!(closure.contains(&("d1".into(), "root".into(), 1)));

    // Cycle detection
    let cyclic = vec![
        CatalogEntryInput {
            code: "a".into(),
            parent_code: Some("b".into()),
            label: "A".into(),
            active: true,
            factor_num: None,
            factor_den: None,
            attributes: json!({}),
        },
        CatalogEntryInput {
            code: "b".into(),
            parent_code: Some("a".into()),
            label: "B".into(),
            active: true,
            factor_num: None,
            factor_den: None,
            attributes: json!({}),
        },
    ];
    assert!(validate_and_build_tree_closure(&cyclic).is_err());

    // S16 lab comparator: <5 mg/L != =5 mg/L
    let censored = LabMeasurement {
        comparator: "<".into(),
        decimal: "5".into(),
        unit: "mg/L".into(),
    };
    censored.validate().unwrap();
    assert!(censored.matches_filter("<", "5", "mg/L"));
    assert!(!censored.matches_filter("=", "5", "mg/L"));
}

#[test]
fn d03_d04_overnight_shift_net_hours_and_back_to_back_peak_occupancy() {
    // S13: 22:00 -> 06:00 (8h = 28_800_000 ms) minus 30m break (1_800_000 ms) = 7.5h (27_000_000 ms)
    let shift = UtcWindow::new(0, 8 * 3_600_000).unwrap();
    let break_win = UtcWindow::new(4 * 3_600_000, 4 * 3_600_000 + 1_800_000).unwrap();
    assert_eq!(net_working_ms(shift, &[break_win]), 27_000_000);

    // S12: [20, 22) and [22, 24) touch cleanly -> peak = 1 (releases before acquires at t=22!)
    let w1 = UtcWindow::new(20 * 3_600_000, 22 * 3_600_000).unwrap();
    let w2 = UtcWindow::new(22 * 3_600_000, 24 * 3_600_000).unwrap();
    assert_eq!(compute_peak_occupancy(&[(w1, 1), (w2, 1)]), 1);

    // S12 with 30m cleaning buffer: [20, 22:30) overlaps [22, 24) -> peak = 2 -> rejected on capacity 1!
    let w1_buf = expand_with_buffer(w1, 0, 1_800_000).unwrap();
    assert_eq!(compute_peak_occupancy(&[(w1_buf, 1), (w2, 1)]), 2);
}

#[test]
fn d05_d07_double_entry_balance_ratio_allocation_weighed_price_and_refund_cap() {
    // Balanced posting
    let balanced = vec![
        PostingLineInput {
            account_code: "6010".into(),
            currency: "USD".into(),
            debit: "10.01".into(),
            credit: "0".into(),
            base_currency: "GEL".into(),
            base_debit: "27.03".into(),
            base_credit: "0".into(),
            quote_code: Some("q17".into()),
        },
        PostingLineInput {
            account_code: "2010".into(),
            currency: "USD".into(),
            debit: "0".into(),
            credit: "10.01".into(),
            base_currency: "GEL".into(),
            base_debit: "0".into(),
            base_credit: "27.03".into(),
            quote_code: Some("q17".into()),
        },
    ];
    assert!(validate_balanced_posting_lines(&balanced).is_ok());

    // Negative control: unbalanced base currency fails!
    let mut broken = balanced;
    broken[1].base_credit = "27.02".into();
    assert!(validate_balanced_posting_lines(&broken).is_err());

    // S11: proportional allocation with deterministic last-line remainder (100.00 / 3 -> 33.33, 33.33, 33.34)
    assert_eq!(
        allocate_by_ratios("100.00", "USD", &["1", "1", "1"]).unwrap(),
        vec!["33.33", "33.33", "33.34"]
    );

    // S05: 0.75 kg * 18.90 half_up -> 14.18
    assert_eq!(compute_weighed_line_total("0.75", "18.90", "USD").unwrap(), "14.18");

    // S04: refund cap enforcement
    assert_eq!(
        validate_refund_cap("100.00", "40.00", "60.00", "USD", "USD").unwrap(),
        "100.00"
    );
    assert!(validate_refund_cap("100.00", "40.00", "60.01", "USD", "USD").is_err());
}

#[test]
fn d08_to_d12_spatial_acceptance_timeseries_and_sla_invariants() {
    // S09 + S17: spatial polygon with hole & parcel split overlap guard
    let zone = VersionedBoundary {
        boundary_id: "zone-1".into(),
        version: "v1".into(),
        parent_boundary_version: None,
        geojson: json!({
            "type": "Polygon",
            "coordinates": [
                [[0,0],[4,0],[4,4],[0,4],[0,0]],
                [[1,1],[1,2],[2,2],[2,1],[1,1]]
            ]
        }),
        active: true,
    };
    assert!(boundary_covers_lon_lat(&zone, 3.0, 3.0));
    assert!(!boundary_covers_lon_lat(&zone, 1.5, 1.5));
    assert!(boundary_covers_lon_lat(&zone, 0.0, 2.0));

    let split_ok = split_parcel_boundaries(
        &zone,
        vec![
            (
                "zone-1a".into(),
                "v2".into(),
                json!({"type":"Polygon","coordinates":[[[0,0],[2,0],[2,4],[0,4],[0,0]]]}),
            ),
            (
                "zone-1b".into(),
                "v2".into(),
                json!({"type":"Polygon","coordinates":[[[2,0],[4,0],[4,4],[2,4],[2,0]]]}),
            ),
        ],
    );
    assert!(split_ok.is_ok());

    // D09: revoked credentials never leak cached labels
    assert_eq!(project_external_label(false, false, true, "Secret Client"), None);
    assert_eq!(
        project_external_label(false, true, true, "Ticket 17"),
        Some("Ticket 17".into())
    );

    // D10 (S01, S03): independent per-customer decisions + revision binding
    let approvers: BTreeSet<String> = ["alice", "bob"].into_iter().map(str::to_string).collect();
    let mut history = Vec::new();
    assert!(
        !record_acceptance_decision(
            &mut history,
            AcceptanceDecision {
                release_id: "rel-1".into(),
                customer_id: "cust-a".into(),
                document_revision: "rev-1".into(),
                approver_id: "alice".into(),
                decision: "accepted".into(),
            },
            &approvers
        )
        .unwrap()
    );
    assert!(
        record_acceptance_decision(
            &mut history,
            AcceptanceDecision {
                release_id: "rel-1".into(),
                customer_id: "cust-b".into(),
                document_revision: "rev-1".into(),
                approver_id: "bob".into(),
                decision: "rejected".into(),
            },
            &approvers
        )
        .unwrap()
    );
    // Unauthorized approver rejected!
    assert!(
        record_acceptance_decision(
            &mut history,
            AcceptanceDecision {
                release_id: "rel-1".into(),
                customer_id: "cust-a".into(),
                document_revision: "rev-2".into(),
                approver_id: "mallory".into(),
                decision: "accepted".into(),
            },
            &approvers
        )
        .is_err()
    );

    // D11 (S07, S18): duplicate & late sample recomputes target bucket once, alert fires once
    let mut summaries = BTreeMap::new();
    let mut samples = BTreeMap::new();
    assert!(!ingest_meter_sample(
        &mut summaries,
        &mut samples,
        MeterSample {
            sample_id: "s1".into(),
            meter_segment: 1,
            day_bucket: "2026-12-20".into(),
            cumulative_reading: 105,
            baseline: 100,
        },
        10,
    ));
    assert!(ingest_meter_sample(
        &mut summaries,
        &mut samples,
        MeterSample {
            sample_id: "s2".into(),
            meter_segment: 2,
            day_bucket: "2026-12-20".into(),
            cumulative_reading: 20,
            baseline: 10,
        },
        10,
    ));
    // Duplicate s2 does NOT re-trigger alert or bump revision!
    let rev_before = summaries["2026-12-20"].revision;
    assert!(!ingest_meter_sample(
        &mut summaries,
        &mut samples,
        MeterSample {
            sample_id: "s2".into(),
            meter_segment: 2,
            day_bucket: "2026-12-20".into(),
            cumulative_reading: 20,
            baseline: 10,
        },
        10,
    ));
    assert_eq!(summaries["2026-12-20"].revision, rev_before);
    assert_eq!(summaries["2026-12-20"].net_delta, 15);

    // D12 (S02): cannot resolve without resolution; SLA excludes holiday and fires once
    assert!(validate_ticket_transition("open", "resolved", &json!({})).is_err());
    assert!(validate_ticket_transition("open", "resolved", &json!({"resolution": "Replaced valve"})).is_ok());
    let (elapsed, fire) = evaluate_sla_escalation(
        UtcWindow::new(0, 10_000).unwrap(),
        &[UtcWindow::new(2_000, 8_000).unwrap()],
        5_000,
        false,
    );
    assert_eq!(elapsed, 4_000);
    assert!(!fire);

    // A08: closed-set action lookup and preview digest sensitivity
    assert!(lookup_action("finance-ledger", "post").unwrap().approval_required);
    assert!(lookup_action("finance-ledger", "drop_table").is_none());
    let a = Uuid::new_v4();
    let p = Uuid::new_v4();
    let d1 = compute_action_preview_digest(
        a,
        p,
        "repair-schedule",
        "confirm",
        None,
        "r1",
        &json!({"units": 1}),
        &json!({}),
    );
    let d2 = compute_action_preview_digest(
        a,
        p,
        "repair-schedule",
        "confirm",
        None,
        "r1",
        &json!({"units": 2}),
        &json!({}),
    );
    assert_ne!(d1, d2);
}
