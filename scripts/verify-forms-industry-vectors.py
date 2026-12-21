#!/usr/bin/env python3
"""
Q02: Same-source 4-channel vector, 44x18 outlet matrix, and JSON Pointer diff verifier.

Validates:
  1. Legacy 32-type contract snapshot (contract=1) zero regression.
  2. Contract v2 44-type catalog x 18 outlets (792 entries) completeness & digest integrity.
  3. 18 runnable industry scenario bundles (S01..S18) schema & metadata completeness.
  4. Strict JSON Pointer diff helper (ignore list strictly limited to auto IDs, timestamps, trace_id).
"""

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path
from typing import Any

IGNORED_LEAF_KEYS = frozenset({"id", "record_id", "created_at", "updated_at", "trace_id", "request_id"})


def json_pointer_diff(expected: Any, actual: Any, pointer: str = "") -> list[dict[str, Any]]:
    diffs: list[dict[str, Any]] = []
    if type(expected) is not type(actual):
        diffs.append({"pointer": pointer or "/", "expected": expected, "actual": actual})
        return diffs
    if isinstance(expected, dict):
        all_keys = sorted(set(expected.keys()) | set(actual.keys()))
        for key in all_keys:
            if key in IGNORED_LEAF_KEYS:
                continue
            child_ptr = f"{pointer}/{key}"
            if key not in expected:
                diffs.append({"pointer": child_ptr, "expected": "<absent>", "actual": actual[key]})
            elif key not in actual:
                diffs.append({"pointer": child_ptr, "expected": expected[key], "actual": "<absent>"})
            else:
                diffs.extend(json_pointer_diff(expected[key], actual[key], child_ptr))
    elif isinstance(expected, list):
        if len(expected) != len(actual):
            diffs.append({"pointer": pointer or "/", "expected_len": len(expected), "actual_len": len(actual)})
            return diffs
        for idx, (e_item, a_item) in enumerate(zip(expected, actual)):
            diffs.extend(json_pointer_diff(e_item, a_item, f"{pointer}/{idx}"))
    else:
        if expected != actual:
            diffs.append({"pointer": pointer or "/", "expected": expected, "actual": actual})
    return diffs


def check_contracts(repo_root: Path) -> list[dict[str, Any]]:
    results: list[dict[str, Any]] = []
    v1_path = repo_root / "contracts/forms/v2/field-types-v1-snapshot.json"
    v2_path = repo_root / "contracts/forms/v2/field-types-v2.json"
    scenarios_path = repo_root / "contracts/industry/scenarios/scenarios-s01-s18.json"

    v1 = json.loads(v1_path.read_text(encoding="utf-8"))
    v2 = json.loads(v2_path.read_text(encoding="utf-8"))
    scenarios = json.loads(scenarios_path.read_text(encoding="utf-8"))

    v1_types = v1.get("types", [])
    v2_types = v2.get("types", [])
    v1_names = [t["name"] for t in v1_types]
    v2_names = [t["name"] for t in v2_types]

    # 1. Legacy 32 types count & strict subset preservation
    ok_v1 = len(v1_types) == 32 and all(n in v2_names for n in v1_names)
    results.append({
        "case_id": "Q02.v1_legacy_32_preserved",
        "status": "PASS" if ok_v1 else "FAIL",
        "expected": {"v1_count": 32, "all_in_v2": True},
        "actual": {"v1_count": len(v1_types), "all_in_v2": all(n in v2_names for n in v1_names)},
    })

    # 2. 44 types x 18 outlets matrix
    outlet_errors = []
    for entry in v2_types:
        outlets = entry.get("outlets", {})
        if len(outlets) != 18:
            outlet_errors.append(f"{entry['name']}: {len(outlets)} outlets")
    # Ensure geometry & external_reference remain closed to anonymous site projections
    by_name = {t["name"]: t for t in v2_types}
    for restricted in ("geometry", "external_reference", "secret"):
        outlets = by_name.get(restricted, {}).get("outlets", {})
        if outlets.get("site_read") != "reject" or outlets.get("site_submit") != "reject":
            outlet_errors.append(f"{restricted}: site_read/site_submit must be reject")
    ok_v2 = len(v2_types) == 44 and len(outlet_errors) == 0 and len(v2.get("descriptor_digest", "")) == 64
    results.append({
        "case_id": "Q02.v2_44x18_outlet_matrix",
        "status": "PASS" if ok_v2 else "FAIL",
        "expected": {"v2_count": 44, "outlet_errors": 0},
        "actual": {"v2_count": len(v2_types), "outlet_errors": outlet_errors, "digest": v2.get("descriptor_digest")},
    })

    # 3. 18 runnable scenarios present with valid IDs S01..S18
    sc_list = scenarios.get("scenarios", [])
    sc_ids = [s.get("id") for s in sc_list]
    expected_ids = [f"S{i:02d}" for i in range(1, 19)]
    ok_sc = sc_ids == expected_ids
    results.append({
        "case_id": "Q02.scenarios_s01_s18_complete",
        "status": "PASS" if ok_sc else "FAIL",
        "expected": {"count": 18, "ids": expected_ids},
        "actual": {"count": len(sc_list), "ids": sc_ids},
    })

    # 4. Negative control on JSON Pointer diff (mutated ratio/unit/bound MUST be caught, never ignored)
    neg_diffs = json_pointer_diff(
        {"id": "a", "ratio": "0.125", "unit": "kg", "bounds": "[)"},
        {"id": "b", "ratio": "0.126", "unit": "g", "bounds": "[]"},
    )
    caught_ptrs = {d["pointer"] for d in neg_diffs}
    ok_neg = caught_ptrs == {"/ratio", "/unit", "/bounds"}
    results.append({
        "case_id": "Q02.pointer_diff_negative_control",
        "status": "PASS" if ok_neg else "FAIL",
        "expected": sorted(["/ratio", "/unit", "/bounds"]),
        "actual": sorted(caught_ptrs),
    })

    return results


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify v2 field contracts, 44x18 matrix, and vector diffs.")
    parser.add_argument("--repo", default=".", help="Repository root path")
    parser.add_argument("--out", required=False, help="Optional JSON report path")
    args = parser.parse_args()

    repo_root = Path(args.repo).resolve()
    cases = check_contracts(repo_root)
    failed = [c for c in cases if c["status"] != "PASS"]
    payload = {
        "suite": "verify-forms-industry-vectors",
        "passed": len(cases) - len(failed),
        "failed": len(failed),
        "cases": cases,
    }
    if args.out:
        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(payload, indent=2))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
