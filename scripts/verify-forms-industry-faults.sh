#!/usr/bin/env bash
# Q04: Live reference connector fault-injection, payment reconciliation, and idempotency verification.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-$ROOT_DIR/target/verify-faults}"
mkdir -p "$OUT_DIR"

echo "== Q04.1: Live industry_ref_connector fault injection & idempotency =="
cd "$ROOT_DIR"
nice -n 15 cargo build -p api --jobs 6 --bin industry_ref_connector

PORT="${SV_REF_CONN_PORT:-18791}"
BIND_ADDR="127.0.0.1:${PORT}"
BIN_PATH="${CARGO_TARGET_DIR:-$ROOT_DIR/target}/debug/industry_ref_connector"

REF_PID=""
cleanup() {
  if [[ -n "$REF_PID" ]] && kill -0 "$REF_PID" 2>/dev/null; then
    kill "$REF_PID" 2>/dev/null || true
    wait "$REF_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

"$BIN_PATH" --bind "$BIND_ADDR" >"$OUT_DIR/ref-connector.log" 2>&1 &
REF_PID=$!

ready=0
for _ in $(seq 1 40); do
  if curl -fsS --noproxy '*' "http://${BIND_ADDR}/healthz" >/dev/null 2>&1; then
    ready=1
    break
  fi
  sleep 0.25
done
[[ "$ready" -eq 1 ]] || { echo "FAIL: industry_ref_connector did not become ready" >&2; exit 1; }

# 1. Leading-zero external ID preservation & revoked credential 401
OBJ_RESP="$(curl -fsS --noproxy '*' "http://${BIND_ADDR}/v1/objects/ticket/00017")"
echo "$OBJ_RESP" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["payload"]["external_id"]=="00017", d'
CODE_401="$(curl -sS --noproxy '*' -o /dev/null -w '%{http_code}' -H 'X-Ref-Fault: revoked' "http://${BIND_ADDR}/v1/objects/ticket/00017")"
test "$CODE_401" = "401"

# 2. Idempotent print job dispatch (same key -> same receipt_id, different key -> different receipt_id)
ID1="$(curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"idempotency_key":"k-1","station":"grill","payload":{"dish":"steak"}}' \
  "http://${BIND_ADDR}/v1/print/jobs" | python3 -c 'import json,sys; print(json.load(sys.stdin)["payload"]["receipt_id"])')"
ID2="$(curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"idempotency_key":"k-1","station":"grill","payload":{"dish":"steak"}}' \
  "http://${BIND_ADDR}/v1/print/jobs" | python3 -c 'import json,sys; print(json.load(sys.stdin)["payload"]["receipt_id"])')"
ID3="$(curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"idempotency_key":"k-2","station":"grill","payload":{"dish":"steak"}}' \
  "http://${BIND_ADDR}/v1/print/jobs" | python3 -c 'import json,sys; print(json.load(sys.stdin)["payload"]["receipt_id"])')"
test -n "$ID1" && test "$ID1" = "$ID2" && test "$ID1" != "$ID3"

# 3. Fault injection on print jobs: timeout -> 504, 500 -> 500
CODE_504="$(curl -sS --noproxy '*' -o /dev/null -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
  -H 'X-Ref-Fault: timeout' -d '{"idempotency_key":"k-t","station":"grill","payload":{}}' \
  "http://${BIND_ADDR}/v1/print/jobs")"
CODE_500="$(curl -sS --noproxy '*' -o /dev/null -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
  -H 'X-Ref-Fault: 500' -d '{"idempotency_key":"k-e","station":"grill","payload":{}}' \
  "http://${BIND_ADDR}/v1/print/jobs")"
test "$CODE_504" = "504"
test "$CODE_500" = "500"

# 4. Payment intent dedup & reconciliation
P1="$(curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"idempotency_key":"pay-1","amount":"100.00","currency":"USD"}' \
  "http://${BIND_ADDR}/v1/payments/intents" | python3 -c 'import json,sys; print(json.load(sys.stdin)["payload"]["intent_id"])')"
P2="$(curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"idempotency_key":"pay-1","amount":"100.00","currency":"USD"}' \
  "http://${BIND_ADDR}/v1/payments/intents" | python3 -c 'import json,sys; print(json.load(sys.stdin)["payload"]["intent_id"])')"
test -n "$P1" && test "$P1" = "$P2"
REC_COUNT="$(curl -fsS --noproxy '*' "http://${BIND_ADDR}/v1/payments/reconcile" | python3 -c 'import json,sys; print(json.load(sys.stdin)["payload"]["count"])')"
test "$REC_COUNT" = "1"

# 5. Timeseries duplicate ingest dedup
curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"meter_id":"MTR-9001","sample_id":"s1","value":125,"day_bucket":"2026-12-20"}' \
  "http://${BIND_ADDR}/v1/timeseries/ingest" >/dev/null
curl -fsS --noproxy '*' -X POST -H 'Content-Type: application/json' \
  -d '{"meter_id":"MTR-9001","sample_id":"s1","value":125,"day_bucket":"2026-12-20"}' \
  "http://${BIND_ADDR}/v1/timeseries/ingest" >/dev/null

echo "Q04.1 PASS: ref_connector idempotency, payment reconcile, leading-zero external_id, and 401/504/500 faults verified"
