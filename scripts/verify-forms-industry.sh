#!/usr/bin/env bash
# Q01: Unified fail-closed verification runner for SV-FIELDS-2F18D95 (N01..N10).
#
# Usage:
#   scripts/verify-forms-industry.sh --freeze-manifest <path>
#   scripts/verify-forms-industry.sh --node N01..N10 --manifest <path> --out <dir>
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

MODE=""
NODE_ID=""
MANIFEST_PATH=""
OUT_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --freeze-manifest)
      MODE="freeze"
      MANIFEST_PATH="$2"
      shift 2
      ;;
    --node)
      MODE="node"
      NODE_ID="$2"
      shift 2
      ;;
    --manifest)
      MANIFEST_PATH="$2"
      shift 2
      ;;
    --out)
      OUT_DIR="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage:"
      echo "  $0 --freeze-manifest <path>"
      echo "  $0 --node N01..N10 --manifest <path> --out <dir>"
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if [[ "$MODE" == "freeze" ]]; then
  [[ -n "$MANIFEST_PATH" ]] || { echo "FAIL: --freeze-manifest requires a path" >&2; exit 2; }
  if [[ -n "$(git status --porcelain)" ]]; then
    echo "FAIL: working tree is not clean; commit all work before freezing candidate" >&2
    exit 1
  fi
  python3 - "$ROOT_DIR" "$MANIFEST_PATH" <<'PY'
import hashlib, json, subprocess, sys
from pathlib import Path

root = Path(sys.argv[1])
out_path = Path(sys.argv[2])

def git(*args):
    return subprocess.check_output(["git", *args], cwd=root, text=True).strip()

def sha256_file(p: Path) -> str:
    return f"sha256:{hashlib.sha256(p.read_bytes()).hexdigest()}"

work_ids = (
    [f"C{i:02d}" for i in range(1, 5)]
    + [f"F{i:02d}" for i in range(1, 13)]
    + [f"B{i:02d}" for i in range(1, 13)]
    + [f"A{i:02d}" for i in range(1, 9)]
    + [f"U{i:02d}" for i in range(1, 10)]
    + [f"E{i:02d}" for i in range(1, 9)]
    + [f"D{i:02d}" for i in range(1, 13)]
    + [f"P{i:02d}" for i in range(1, 10)]
    + [f"S{i:02d}" for i in range(1, 19)]
    + [f"Q{i:02d}" for i in range(1, 6)]
)
assert len(work_ids) == 97

migrations = sorted((root / "migrations").glob("[0-9][0-9][0-9][0-9]_*.sql"))
migration_head = migrations[-1].name if migrations else None
assert migration_head is not None and len(migrations) >= 190, f"expected >=190 migrations, found {len(migrations)}"

lockfiles = {}
for rel in ("Cargo.lock", "frontend/bun.lock", "site/bun.lock"):
    p = root / rel
    if p.is_file():
        lockfiles[rel] = sha256_file(p)

fixture_hasher = hashlib.sha256()
for rel in (
    "contracts/forms/v2/field-types-v1-snapshot.json",
    "contracts/forms/v2/field-types-v2.json",
    "contracts/industry/scenarios/scenarios-s01-s18.json",
):
    fixture_hasher.update((root / rel).read_bytes())

manifest = {
    "state": "CODE_COMPLETE",
    "base_sha": "2f18d9594e56c73df7349f6583ca763826e2f88e",
    "candidate_sha": git("rev-parse", "HEAD"),
    "tree": git("rev-parse", "HEAD^{tree}"),
    "toolchain": {
        "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        "bun": subprocess.check_output(["bun", "--version"], text=True).strip(),
    },
    "lockfiles": lockfiles,
    "migration_head": migration_head,
    "contract_version": 2,
    "package_digests": {},
    "artifact_digests": {},
    "fixture_digest": f"sha256:{fixture_hasher.hexdigest()}",
    "work_items": {wid: "CODE_COMPLETE" for wid in work_ids},
}
out_path.parent.mkdir(parents=True, exist_ok=True)
out_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
print(f"Frozen CODE_COMPLETE manifest at {out_path} (candidate_sha={manifest['candidate_sha']}, work_items=97)")
PY
  exit 0
fi

[[ "$MODE" == "node" && -n "$NODE_ID" && -n "$MANIFEST_PATH" && -n "$OUT_DIR" ]] || {
  echo "Usage: $0 --node N01..N10 --manifest <path> --out <dir>" >&2
  exit 2
}

[[ -f "$MANIFEST_PATH" ]] || { echo "FAIL: manifest not found: $MANIFEST_PATH" >&2; exit 2; }
if [[ -n "$(git status --porcelain)" ]]; then
  echo "FAIL: working tree is dirty; nodes must run on a clean frozen candidate" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"

# Verify manifest state == CODE_COMPLETE and candidate_sha == git HEAD
HEAD_SHA="$(git rev-parse HEAD)"
MANIFEST_DIGEST="sha256:$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$MANIFEST_PATH")"
python3 - "$MANIFEST_PATH" "$HEAD_SHA" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
head = sys.argv[2]
assert m.get("state") == "CODE_COMPLETE", f"manifest state must be CODE_COMPLETE, got {m.get('state')}"
assert m.get("candidate_sha") == head, f"candidate_sha mismatch: manifest={m.get('candidate_sha')} head={head}"
assert len(m.get("work_items", {})) == 97, "manifest must list all 97 work items"
assert all(v == "CODE_COMPLETE" for v in m["work_items"].values()), "all 97 work items must be CODE_COMPLETE"
PY

STARTED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
CASES_NDJSON="$OUT_DIR/${NODE_ID}.cases.ndjson"
: > "$CASES_NDJSON"
NODE_FAILED=0
NODE_BLOCKED=0

run_case() {
  local case_id="$1"
  local actor_class="$2"
  local transport="$3"
  local expected="$4"
  shift 4
  local c_start c_end log_file status reason
  c_start="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  log_file="$OUT_DIR/${case_id}.log"
  set +e
  (
    set -euo pipefail
    "$@"
  ) >"$log_file" 2>&1
  local rc=$?
  set -e
  c_end="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  if [[ "$rc" -eq 0 ]]; then
    status="PASS"
    reason=""
  elif [[ "$rc" -eq 77 ]]; then
    status="BLOCKED"
    reason="$(tail -n 3 "$log_file" | tr '\n' ' ')"
    NODE_BLOCKED=$((NODE_BLOCKED + 1))
  else
    status="FAIL"
    reason="$(tail -n 5 "$log_file" | tr '\n' ' ')"
    NODE_FAILED=$((NODE_FAILED + 1))
  fi
  python3 - "$CASES_NDJSON" "$HEAD_SHA" "$MANIFEST_DIGEST" "$NODE_ID" "$case_id" "$actor_class" "$transport" "$expected" "$status" "$c_start" "$c_end" "$log_file" "$reason" <<'PY'
import json, sys
out, sha, md, node, cid, actor, tr, exp, st, s, e, logf, reason = sys.argv[1:]
rec = {
    "candidate_sha": sha,
    "manifest_digest": md,
    "node_id": node,
    "case_id": cid,
    "fixture_digest": None,
    "actor_class": actor,
    "transport": tr,
    "expected": exp,
    "actual": st,
    "status": st,
    "started_at": s,
    "finished_at": e,
    "artifact_paths": [logf],
    "failure_reason": reason or None,
}
with open(out, "a", encoding="utf-8") as f:
    f.write(json.dumps(rec) + "\n")
print(f"[{node}] {cid}: {st}")
PY
}

# Helper for ephemeral PG18 container (via podman); executes inside run_case subshell so EXIT trap is safe.
run_pg18_migrations_and_dr() {
  local mode="$1"
  command -v podman >/dev/null 2>&1 || { echo "BLOCKED: podman not available for ephemeral PG18"; return 77; }
  local cname="sv-verify-${NODE_ID}-$$"
  local port=$((54500 + (RANDOM % 400)))
  trap "podman rm -f '$cname' >/dev/null 2>&1 || true" EXIT
  podman run -d --name "$cname" -e POSTGRES_PASSWORD=svtest -e POSTGRES_DB=sylvode -p "127.0.0.1:${port}:5432" docker.io/library/postgres:18 >/dev/null
  local ok=0
  for _ in $(seq 1 40); do
    if podman exec "$cname" pg_isready -U postgres -d sylvode >/dev/null 2>&1; then
      ok=1
      break
    fi
    sleep 0.5
  done
  [[ "$ok" -eq 1 ]] || { echo "FAIL: PG18 did not become ready"; return 1; }
  shopt -s nullglob
  local files=(migrations/[0-9][0-9][0-9][0-9]_*.sql)
  shopt -u nullglob
  [[ "${#files[@]}" -ge 190 ]] || { echo "FAIL: expected >=190 migration files, got ${#files[@]}"; return 1; }
  for f in "${files[@]}"; do
    podman exec -i "$cname" psql -U postgres -d sylvode -1 -v ON_ERROR_STOP=1 < "$f" >/dev/null
  done
  echo "Applied ${#files[@]} migrations cleanly (head=${files[${#files[@]}-1]})"
  # Verify key tables and canonical 3-arg sv_form_unique_key semantics (fail-closed)
  local table_count unique_checks
  table_count="$(podman exec "$cname" psql -U postgres -d sylvode -tAc "
    SELECT count(*) FROM information_schema.tables
    WHERE table_schema='public' AND (table_name LIKE 'form_typed_%' OR table_name LIKE 'industry_%');
  ")"
  echo "typed+industry table count=$table_count"
  [[ "$table_count" -ge 14 ]] || { echo "FAIL: expected >=14 typed+industry tables, got $table_count"; return 1; }
  unique_checks="$(podman exec "$cname" psql -U postgres -d sylvode -tAc "
    SELECT (
      sv_form_unique_key(
        '00000000-0000-0000-0000-000000000001'::uuid,
        '{\"c\":{\"system\":\"s\",\"version\":\"1\",\"code\":\"C1\",\"display\":\"A\"}}'::jsonb,
        '[{\"key\":\"c\",\"type\":\"coded_value\"}]'::jsonb
      ) = sv_form_unique_key(
        '00000000-0000-0000-0000-000000000002'::uuid,
        '{\"c\":{\"system\":\"s\",\"version\":\"1\",\"code\":\"C1\",\"display\":\"B\"}}'::jsonb,
        '[{\"key\":\"c\",\"type\":\"coded_value\"}]'::jsonb
      )
    ) || '|' || (
      sv_form_unique_key(
        '00000000-0000-0000-0000-000000000001'::uuid,
        '{\"e\":{\"connection\":\"erp\",\"kind\":\"ticket\",\"external_id\":\"00017\"}}'::jsonb,
        '[{\"key\":\"e\",\"type\":\"external_reference\"}]'::jsonb
      ) <> sv_form_unique_key(
        '00000000-0000-0000-0000-000000000002'::uuid,
        '{\"e\":{\"connection\":\"erp\",\"kind\":\"ticket\",\"external_id\":\"17\"}}'::jsonb,
        '[{\"key\":\"e\",\"type\":\"external_reference\"}]'::jsonb
      )
    );
  ")"
  echo "sv_form_unique_key checks=$unique_checks"
  [[ "$unique_checks" == "true|true" ]] || { echo "FAIL: sv_form_unique_key check failed ($unique_checks)"; return 1; }
  if [[ "$mode" == "dr" ]]; then
    # Backup and restore into an isolated second database and verify identical table parity
    podman exec "$cname" createdb -U postgres sylvode_restore
    podman exec "$cname" pg_dump -U postgres sylvode | podman exec -i "$cname" psql -U postgres -d sylvode_restore -v ON_ERROR_STOP=1 >/dev/null
    local c1 c2
    c1="$(podman exec "$cname" psql -U postgres -d sylvode -tAc "SELECT count(*) FROM information_schema.tables WHERE table_schema='public'")"
    c2="$(podman exec "$cname" psql -U postgres -d sylvode_restore -tAc "SELECT count(*) FROM information_schema.tables WHERE table_schema='public'")"
    test "$c1" = "$c2"
    echo "DR restore parity verified: tables=$c1"
  fi
}

case "$NODE_ID" in
  N01)
    run_case "N01.rust_fmt_check" "builder" "local" "rustfmt clean" cargo fmt --all -- --check
    run_case "N01.workspace_check" "builder" "local" "workspace compiles" nice -n 15 cargo check --workspace --jobs 6
    run_case "N01.contracts_check" "builder" "local" "contracts up to date" nice -n 15 cargo run -p api --jobs 6 --bin export_field_contracts -- --check
    run_case "N01.vectors_44x18" "builder" "local" "44x18 matrix & v1/v2 verified" python3 scripts/verify-forms-industry-vectors.py --repo "$ROOT_DIR" --out "$OUT_DIR/vectors.json"
    run_case "N01.skillgen_check_lint" "builder" "local" "skillgen clean" bash -c 'nice -n 15 cargo run -p mcp-server --jobs 6 --bin sylvode-skillgen -- --check && nice -n 15 cargo run -p mcp-server --jobs 6 --bin sylvode-skillgen -- --lint'
    run_case "N01.frontend_build" "builder" "web" "frontend check+build clean" bash -c 'cd frontend && nice -n 15 bun run check && nice -n 15 bun run build'
    run_case "N01.site_build" "builder" "site" "site tsc+build clean" bash -c 'cd site && nice -n 15 bun x tsc --noEmit && nice -n 15 bun run build'
    ;;
  N02)
    run_case "N02.pg18_full_migrations" "dba" "postgres18" "all migrations apply cleanly & unique keys verified" run_pg18_migrations_and_dr "migrate"
    run_case "N02.projection_engine_tests" "dba" "api" "typed projections & backfill tests pass" nice -n 15 cargo test -p api --jobs 6 --lib forms::typed_engine_tests -- --test-threads=4
    ;;
  N03)
    run_case "N03.field_types_and_vectors" "user" "rest" "F01-F12 vectors & tzif/currency pass" nice -n 15 cargo test -p api --jobs 6 --lib forms::types -- --test-threads=4
    run_case "N03.sv_rules_cel_v2" "user" "rest" "CEL typed accessors pass" nice -n 15 cargo test -p sv-rules --jobs 6 -- --test-threads=4
    run_case "N03.api_catalogue_and_scopes" "bot" "rest" "catalogue, scoped_bot_body_ids & flow_typed_error_gate pass" bash -c 'nice -n 15 cargo test -p api --jobs 6 --lib catalogue -- --test-threads=4 && nice -n 15 cargo test -p api --jobs 6 --lib scoped_bot_body_ids -- --test-threads=4 && nice -n 15 cargo test -p api --jobs 6 --test flow_typed_error_gate -- --test-threads=4'
    ;;
  N04)
    run_case "N04.frontend_all_tests" "editor" "web" "all frontend unit & contract tests (242 files) pass" bash -c 'cd frontend && nice -n 15 bun run test'
    run_case "N04.frontend_lint" "editor" "web" "prettier+eslint clean" bash -c 'cd frontend && nice -n 15 bun run lint'
    run_case "N04.site_v2_tests" "visitor" "site" "site v2 tests + biome clean" bash -c 'cd site && nice -n 15 bun run lint && nice -n 15 bun test'
    run_case "N04.api_site_projection" "visitor" "site" "api site projection tests pass" nice -n 15 cargo test -p api --jobs 6 --lib site::projection -- --test-threads=4
    run_case "N04.plugin_data_plane" "plugin" "web" "plugin readable whitelist & projection tests pass" nice -n 15 cargo test -p api --jobs 6 --lib routes::plugin_package::extension -- --test-threads=4
    ;;
  N05)
    run_case "N05.mcp_unit_and_registry" "bot" "mcp" "all 189 tools, baseline, OAuth, CLI unit tests pass" nice -n 15 cargo test -p mcp-server --jobs 6 --lib -- --test-threads=4
    run_case "N05.mcp_e2e_transports" "bot" "mcp+cli" "stdio, HTTP, MRTR, tasks, and CLI E2E pass" nice -n 15 cargo test -p mcp-server --jobs 6 --test modern_lifecycle_e2e --test mrtr_http_e2e --test sylvode_shared_commands_e2e --test tasks_ext_http_e2e -- --test-threads=4
    ;;
  N06)
    run_case "N06.sv_package_contracts" "admin" "packages" "sv.industry.v1 contract validation passes" nice -n 15 cargo test -p sv-package --jobs 6 -- --test-threads=4
    run_case "N06.nine_builtin_packages" "admin" "packages" "all 9 upgraded packages pack, verify & fit" nice -n 15 cargo test -p api --jobs 6 --lib extensions::install::template -- --test-threads=4
    run_case "N06.space_factory_assembly" "admin" "spaces" "factory_ops preset & assembly bindings pass" bash -c 'nice -n 15 cargo test -p api --jobs 6 --lib spaces::presets -- --test-threads=4 && nice -n 15 cargo test -p api --jobs 6 --lib drafts::assembly -- --test-threads=4'
    ;;
  N07)
    run_case "N07.industry_services_and_18_scenarios" "operator" "api" "D01-D12 & S01-S18 transaction invariants pass" nice -n 15 cargo test -p api --jobs 6 --lib industry -- --test-threads=4
    run_case "N07.worker_outbox_lane" "worker" "async" "outbox backoff, lease recovery & DLQ pass" nice -n 15 cargo test -p worker --jobs 6 -- --test-threads=4
    ;;
  N08)
    run_case "N08.ref_connector_live_faults" "connector" "http" "live industry_ref_connector idempotency & 504/500/403 faults pass" bash scripts/verify-forms-industry-faults.sh "$OUT_DIR/faults"
    run_case "N08.spatial_and_external_scenarios" "operator" "api" "S09 polygon hole/boundary, S17 parcel split, D09 isolation pass" nice -n 15 cargo test -p api --jobs 6 --lib industry::scenarios_tests -- --test-threads=4
    ;;
  N09)
    run_case "N09.pg18_backup_restore_dr" "dba" "postgres18" "full backup & isolated restore parity passes" run_pg18_migrations_and_dr "dr"
    run_case "N09.security_and_clippy_audit" "auditor" "local" "clippy -D warnings clean across touched crates" nice -n 15 cargo clippy -p sv-rules -p sv-package -p api -p worker -p mcp-server --all-targets --jobs 6 -- -D warnings
    ;;
  N10)
    run_case "N10.legacy_32_and_v2_vectors" "auditor" "4-channel" "legacy 32 & 44x18 regression green" python3 scripts/verify-forms-industry-vectors.py --repo "$ROOT_DIR" --out "$OUT_DIR/n10-vectors.json"
    run_case "N10.builtin_sign_rehearsal" "auditor" "packages" "all 9 builtin packages sign cleanly" bash -c '
      TMP_OUT="$(mktemp -d "${TMPDIR:-/tmp}/sv-n10-pkg.XXXXXX")"
      trap "rm -rf \"$TMP_OUT\"" EXIT
      packages/builtin/build.sh "$TMP_OUT/n10.key" "$TMP_OUT/out"
      test "$(ls "$TMP_OUT/out"/*.svpkg | wc -l | tr -d " ")" -eq 9
    '
    ;;
  *)
    echo "FAIL: unknown node '$NODE_ID' (expected N01..N10)" >&2
    exit 2
    ;;
esac

FINISHED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
NODE_STATUS="PASS"
if [[ "$NODE_FAILED" -gt 0 ]]; then
  NODE_STATUS="FAIL"
elif [[ "$NODE_BLOCKED" -gt 0 ]]; then
  NODE_STATUS="BLOCKED"
fi

python3 - "$OUT_DIR/${NODE_ID}.json" "$OUT_DIR/${NODE_ID}.junit.xml" "$CASES_NDJSON" "$HEAD_SHA" "$MANIFEST_DIGEST" "$NODE_ID" "$NODE_STATUS" "$STARTED_AT" "$FINISHED_AT" <<'PY'
import json, sys, xml.etree.ElementTree as ET
from pathlib import Path

json_out, junit_out, ndjson_in, sha, md, node, status, s, e = sys.argv[1:]
cases = [json.loads(line) for line in Path(ndjson_in).read_text(encoding="utf-8").splitlines() if line.strip()]
payload = {
    "candidate_sha": sha,
    "manifest_digest": md,
    "node_id": node,
    "status": status,
    "started_at": s,
    "finished_at": e,
    "cases": cases,
}
Path(json_out).write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

suite = ET.Element(
    "testsuite",
    name=f"sv-fields-{node}",
    tests=str(len(cases)),
    failures=str(sum(1 for c in cases if c["status"] != "PASS")),
)
for c in cases:
    tc = ET.SubElement(suite, "testcase", classname=node, name=c["case_id"])
    if c["status"] != "PASS":
        ET.SubElement(tc, "failure", type=c["status"], message=str(c.get("failure_reason") or c["status"]))
ET.ElementTree(suite).write(junit_out, encoding="utf-8", xml_declaration=True)
PY

echo "=== Node $NODE_ID finished: $NODE_STATUS (failed=$NODE_FAILED, blocked=$NODE_BLOCKED) ==="
[[ "$NODE_STATUS" == "PASS" ]]
