#!/usr/bin/env python3
"""
Q05: Fail-closed release evidence aggregator for SV-FIELDS-2F18D95 (N01..N10, 193 acceptance groups).

Verifies that every node evidence file matches the exact frozen `candidate_sha` and
`manifest_digest`, aggregates PASS / FAIL / BLOCKED / NOT_RUN counts, writes
`release-evidence.json` + aggregate JUnit XML, and exits non-zero unless 0 FAIL / 0 BLOCKED / 0 NOT_RUN.
"""

import argparse
import hashlib
import json
import sys
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from pathlib import Path

ALL_NODES = [f"N{i:02d}" for i in range(1, 11)]


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description="Aggregate N01..N10 evidence into release-evidence.json")
    parser.add_argument("--manifest", required=True, help="Path to frozen release-manifest.json")
    parser.add_argument("--evidence-dir", required=True, help="Directory containing N01.json..N10.json")
    parser.add_argument("--out", required=True, help="Output path for release-evidence.json")
    parser.add_argument("--junit", required=False, help="Optional aggregate JUnit XML output path")
    args = parser.parse_args()

    manifest_path = Path(args.manifest).resolve()
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest_digest = f"sha256:{sha256_file(manifest_path)}"
    candidate_sha = manifest.get("candidate_sha")
    if manifest.get("state") != "CODE_COMPLETE" or not candidate_sha:
        print("FAIL: manifest is not frozen at CODE_COMPLETE with a candidate_sha", file=sys.stderr)
        return 2

    ev_dir = Path(args.evidence_dir).resolve()
    node_summaries = {}
    records = []
    counts = {"PASS": 0, "FAIL": 0, "BLOCKED": 0, "NOT_RUN": 0}
    mismatches = []

    for node_id in ALL_NODES:
        node_file = ev_dir / f"{node_id}.json"
        if not node_file.is_file():
            node_summaries[node_id] = {"status": "NOT_RUN", "cases": 0}
            counts["NOT_RUN"] += 1
            records.append({
                "candidate_sha": candidate_sha,
                "manifest_digest": manifest_digest,
                "node_id": node_id,
                "case_id": f"{node_id}.missing",
                "fixture_digest": manifest.get("fixture_digest"),
                "actor_class": "system",
                "transport": "harness",
                "expected": "node executed",
                "actual": "missing evidence file",
                "status": "NOT_RUN",
                "started_at": None,
                "finished_at": None,
                "artifact_paths": [],
                "failure_reason": f"{node_file.name} not found",
            })
            continue

        data = json.loads(node_file.read_text(encoding="utf-8"))
        if data.get("candidate_sha") != candidate_sha or data.get("manifest_digest") != manifest_digest:
            mismatches.append(f"{node_id}: candidate_sha or manifest_digest mismatch")
        node_cases = data.get("cases", [])
        node_status = data.get("status", "FAIL")
        node_summaries[node_id] = {
            "status": node_status,
            "cases": len(node_cases),
            "passed": sum(1 for c in node_cases if c.get("status") == "PASS"),
            "failed": sum(1 for c in node_cases if c.get("status") == "FAIL"),
            "blocked": sum(1 for c in node_cases if c.get("status") == "BLOCKED"),
            "not_run": sum(1 for c in node_cases if c.get("status") == "NOT_RUN"),
        }
        for c in node_cases:
            st = c.get("status", "FAIL")
            counts[st] = counts.get(st, 0) + 1
            records.append(c)

    release_allowed = (
        len(mismatches) == 0
        and counts["FAIL"] == 0
        and counts["BLOCKED"] == 0
        and counts["NOT_RUN"] == 0
        and all(node_summaries[n]["status"] == "PASS" for n in ALL_NODES)
    )

    output = {
        "schema": "sv.release_evidence.v1",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "base_sha": manifest.get("base_sha"),
        "candidate_sha": candidate_sha,
        "manifest_digest": manifest_digest,
        "contract_version": manifest.get("contract_version", 2),
        "work_items_total": len(manifest.get("work_items", {})),
        "work_items_complete": sum(1 for v in manifest.get("work_items", {}).values() if v == "CODE_COMPLETE"),
        "version_mismatches": mismatches,
        "counts": counts,
        "nodes": node_summaries,
        "release_allowed": release_allowed,
        "records": records,
    }

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")

    if args.junit:
        suite = ET.Element(
            "testsuite",
            name="sv-fields-industry-release-gate",
            tests=str(len(records)),
            failures=str(counts["FAIL"] + counts["BLOCKED"] + counts["NOT_RUN"]),
        )
        for rec in records:
            tc = ET.SubElement(suite, "testcase", classname=rec["node_id"], name=rec["case_id"])
            if rec["status"] != "PASS":
                fail_el = ET.SubElement(tc, "failure", type=rec["status"], message=str(rec.get("failure_reason") or rec["status"]))
                fail_el.text = json.dumps(rec.get("actual"))
        junit_path = Path(args.junit)
        junit_path.parent.mkdir(parents=True, exist_ok=True)
        ET.ElementTree(suite).write(junit_path, encoding="utf-8", xml_declaration=True)

    print(json.dumps({
        "candidate_sha": candidate_sha,
        "counts": counts,
        "version_mismatches": mismatches,
        "release_allowed": release_allowed,
    }, indent=2))
    return 0 if release_allowed else 1


if __name__ == "__main__":
    sys.exit(main())
