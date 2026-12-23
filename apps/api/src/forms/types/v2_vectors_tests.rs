//! Contract v2 vector suite verifying all 37 positive and negative cases across F01–F12 plus
//! spatial predicates, contract negotiation, and schema minimum-contract checks.

#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use axum::http::{HeaderMap, HeaderValue};
use serde_json::{Value, json};

use super::{
    ScopedCatalogResolver, descriptor_digest_v2, descriptor_document, descriptor_document_v2, geo,
    normalize_with_resolver,
};
use crate::forms::{
    endpoints::resolve_field_contract,
    schema::{parse_field_at, parse_fields, schema_min_contract},
};

const FIELD_VECTORS_JSON: &str = include_str!("fixtures/field-vectors-v2.json");

#[test]
fn all_37_field_vectors_match_exact_spec_expected_and_error_codes() {
    let doc: Value = serde_json::from_str(FIELD_VECTORS_JSON).expect("parse vectors");
    let resolver = ScopedCatalogResolver::from_fixtures_json(&doc["fixtures"]);
    let vectors = doc["vectors"].as_array().expect("vectors array");
    assert_eq!(vectors.len(), 12, "must cover all 12 new field types F01..F12");

    let mut total_cases = 0usize;
    let mut positive_cases = 0usize;
    let mut negative_cases = 0usize;

    for vec_entry in vectors {
        let vec_id = vec_entry["id"].as_str().expect("id");
        let field = parse_field_at(&vec_entry["definition"])
            .unwrap_or_else(|e| panic!("{vec_id} definition failed to parse: {e:?}"));
        assert_eq!(field.field_type, vec_entry["t"].as_str().expect("t"));

        let cases = vec_entry["cases"].as_array().expect("cases");
        for case in cases {
            total_cases += 1;
            let case_id = case["id"].as_str().expect("case id");
            let valid = case["valid"].as_bool().expect("valid");
            let result = normalize_with_resolver(&field, &case["input"], None, &resolver);
            if valid {
                positive_cases += 1;
                let actual = result.unwrap_or_else(|e| panic!("{case_id} expected valid, got error: {:?}", e.code()));
                assert_eq!(actual, case["expected"], "{case_id} canonical read output mismatch");
            } else {
                negative_cases += 1;
                let err = result.expect_err(&format!("{case_id} expected error, got Ok"));
                let expected_code = case["error_code"].as_str().expect("error_code");
                assert_eq!(err.code(), expected_code, "{case_id} error code mismatch");
            }
        }
    }

    assert_eq!(total_cases, 37, "must execute all 37 contract cases");
    assert_eq!(positive_cases, 12);
    assert_eq!(negative_cases, 25);
}

#[test]
fn negative_controls_prove_real_sensitivity_and_spatial_hole_semantics() {
    let doc: Value = serde_json::from_str(FIELD_VECTORS_JSON).expect("parse vectors");
    let mut resolver = ScopedCatalogResolver::from_fixtures_json(&doc["fixtures"]);

    // 1. Mutating quote rate from 2.70 to 3.00 must change base_decimal (27.03 -> 30.03).
    let f08_def = &doc["vectors"][7]["definition"];
    let f08 = parse_field_at(f08_def).expect("f08");
    let f08_input = &doc["vectors"][7]["write"];
    let before = normalize_with_resolver(&f08, f08_input, None, &resolver).expect("before");
    assert_eq!(before["base_decimal"], "27.03");
    if let Some(q) = resolver.quotes.iter_mut().find(|q| q.id == "q17") {
        q.rate = "3.000000000000".to_string();
    }
    let after = normalize_with_resolver(&f08, f08_input, None, &resolver).expect("after");
    assert_eq!(after["base_decimal"], "30.03");

    // 2. S09 spatial polygon with hole: [3,3] covered, hole [1.5,1.5] excluded, boundary [0,2] covered.
    let rings = vec![
        vec![
            geo::Point2D { x: 0.0, y: 0.0 },
            geo::Point2D { x: 4.0, y: 0.0 },
            geo::Point2D { x: 4.0, y: 4.0 },
            geo::Point2D { x: 0.0, y: 4.0 },
            geo::Point2D { x: 0.0, y: 0.0 },
        ],
        vec![
            geo::Point2D { x: 1.0, y: 1.0 },
            geo::Point2D { x: 1.0, y: 2.0 },
            geo::Point2D { x: 2.0, y: 2.0 },
            geo::Point2D { x: 2.0, y: 1.0 },
            geo::Point2D { x: 1.0, y: 1.0 },
        ],
    ];
    assert!(geo::polygon_covers_point(&rings, geo::Point2D { x: 3.0, y: 3.0 }));
    assert!(!geo::polygon_covers_point(&rings, geo::Point2D { x: 1.5, y: 1.5 }));
    assert!(geo::polygon_covers_point(&rings, geo::Point2D { x: 0.0, y: 2.0 }));
    assert!(!geo::polygon_covers_point(&rings, geo::Point2D { x: 5.0, y: 5.0 }));

    // 3. Contract negotiation rules: query, header, mismatch refusal, invalid version refusal.
    let empty = HeaderMap::new();
    assert_eq!(resolve_field_contract(None, &empty).expect("default"), 1);
    assert_eq!(resolve_field_contract(Some("2"), &empty).expect("query 2"), 2);
    assert!(resolve_field_contract(Some("3"), &empty).is_err());

    let mut h2 = HeaderMap::new();
    h2.insert("x-sv-field-contract", HeaderValue::from_static("2"));
    assert_eq!(resolve_field_contract(None, &h2).expect("header 2"), 2);
    assert_eq!(resolve_field_contract(Some("2"), &h2).expect("match 2"), 2);
    assert!(
        resolve_field_contract(Some("1"), &h2).is_err(),
        "mismatched query vs header must fail"
    );

    // 4. Schema minimum contract & strict missing-type rejection for v2 configs.
    let legacy_schema = json!({
        "version": "sv.form.schema.v2",
        "fields": [{"field_id": "fld_title_01", "key": "title", "type": "text"}]
    });
    assert_eq!(schema_min_contract(&legacy_schema), 1);

    let v2_schema = json!({
        "version": "sv.form.schema.v2",
        "fields": [doc["vectors"][0]["definition"].clone()]
    });
    assert_eq!(schema_min_contract(&v2_schema), 2);
    assert_eq!(parse_fields(&v2_schema).expect("parse v2").len(), 1);

    let omitted_type = json!({
        "field_id": "fld_mass_01",
        "key": "mass",
        "quantity": {"v": 1, "dimension": "mass", "units": ["g"], "base_unit": "kg", "unit_set": "mass@1"}
    });
    assert!(
        parse_field_at(&omitted_type).is_err(),
        "v2 field must not silently default to text"
    );

    // 5. Digest stability and legacy/v2 separation.
    assert_eq!(descriptor_digest_v2(), descriptor_document_v2()["descriptor_digest"]);
    assert_eq!(descriptor_document()["types"].as_array().unwrap().len(), 32);
    assert_eq!(descriptor_document_v2()["types"].as_array().unwrap().len(), 44);
}
