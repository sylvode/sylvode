//! Standalone versioned HTTP/HTTPS JSON reference connector server (`E07`).
//!
//! Serves real reference endpoints for integration & `N08` verification:
//! - `GET  /healthz`
//! - `GET  /v1/catalogs/{dataset}` (cursor-paginated catalog entries)
//! - `GET  /v1/objects/{kind}/{external_id}` (case-sensitive external object resolution)
//! - `POST /v1/payments/intents` & `GET /v1/payments/reconcile` (idempotent intents & reconciliation)
//! - `POST /v1/print/jobs` & `GET /v1/print/jobs/{idempotency_key}` (station print dedup + fault injection)
//! - `POST /v1/timeseries/ingest` & `GET /v1/timeseries/{meter_id}` (window pull/push)
//!
//! Usage:
//!   `cargo run -p api --bin industry_ref_connector -- --bind 127.0.0.1:18991`

use std::{collections::BTreeMap, net::SocketAddr, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Default)]
struct RefStore {
    print_jobs: BTreeMap<String, Value>,
    payment_intents: BTreeMap<String, Value>,
    timeseries: BTreeMap<String, Vec<Value>>,
}

#[derive(Clone, Default)]
struct RefState {
    store: Arc<Mutex<RefStore>>,
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default)]
    cursor: Option<usize>,
    #[serde(default = "default_limit")]
    limit: usize,
}

const fn default_limit() -> usize {
    20
}

#[derive(Serialize)]
struct Envelope {
    event_id: String,
    schema_version: &'static str,
    kind: &'static str,
    occurred_at: String,
    source_revision: String,
    correlation_id: String,
    payload: Value,
}

fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "2026-12-21T00:00:00Z".to_string())
}

fn wrap(kind: &'static str, revision: impl Into<String>, payload: Value) -> Json<Envelope> {
    Json(Envelope {
        event_id: Uuid::new_v4().to_string(),
        schema_version: "sv.connector.v1",
        kind,
        occurred_at: now_rfc3339(),
        source_revision: revision.into(),
        correlation_id: Uuid::new_v4().to_string(),
        payload,
    })
}

async fn healthz() -> impl IntoResponse {
    Json(json!({ "status": "ok", "schema_version": "sv.connector.v1" }))
}

async fn get_catalog(Path(dataset): Path<String>, Query(q): Query<PageQuery>) -> impl IntoResponse {
    let all = [
        json!({"code": "F01", "label": "Overheat", "active": true}),
        json!({"code": "F02", "label": "Vibration", "active": true}),
        json!({"code": "F99", "label": "Legacy Fault", "active": false}),
    ];
    let start = q.cursor.unwrap_or(0).min(all.len());
    let limit = q.limit.clamp(1, 100);
    let end = (start + limit).min(all.len());
    let items: Vec<Value> = all.get(start..end).map_or_default(<[Value]>::to_vec);
    let next_cursor = (end < all.len()).then_some(end);
    wrap(
        "catalog.page",
        format!("{dataset}@2026.1"),
        json!({ "dataset": dataset, "items": items, "next_cursor": next_cursor }),
    )
}

async fn get_external_object(
    headers: HeaderMap,
    Path((kind, external_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if headers.get("x-ref-fault").and_then(|v| v.to_str().ok()) == Some("revoked") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"code": "credential_revoked", "message": "connector credential revoked"})),
        )
            .into_response();
    }
    let label = match (kind.as_str(), external_id.as_str()) {
        ("ticket", "00017") => "Ticket 00017",
        ("ticket", "17") => "Ticket 17",
        _ => "External Object",
    };
    wrap(
        "external.object",
        "rev-3",
        json!({
            "kind": kind,
            "external_id": external_id,
            "revision": "3",
            "label": label,
            "verified": true
        }),
    )
    .into_response()
}

#[derive(Deserialize)]
struct PrintJobInput {
    idempotency_key: String,
    station: String,
    #[serde(default)]
    payload: Value,
}

async fn create_print_job(
    State(state): State<RefState>,
    headers: HeaderMap,
    Json(req): Json<PrintJobInput>,
) -> impl IntoResponse {
    if let Some(fault) = headers.get("x-ref-fault").and_then(|v| v.to_str().ok()) {
        if fault == "500" {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"code": "provider_unavailable"})),
            )
                .into_response();
        }
        if fault == "timeout" {
            return (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({"code": "provider_timeout", "pending_confirmation": true})),
            )
                .into_response();
        }
    }
    let receipt = {
        let mut guard = state.store.lock();
        guard
            .print_jobs
            .entry(req.idempotency_key.clone())
            .or_insert_with(|| {
                json!({
                    "receipt_id": Uuid::new_v4().to_string(),
                    "idempotency_key": req.idempotency_key,
                    "station": req.station,
                    "status": "printed",
                    "payload": req.payload,
                })
            })
            .clone()
    };
    wrap("print.receipt", "1", receipt).into_response()
}

async fn get_print_job(State(state): State<RefState>, Path(key): Path<String>) -> impl IntoResponse {
    let guard = state.store.lock();
    guard.print_jobs.get(&key).map_or_else(
        || (StatusCode::NOT_FOUND, Json(json!({"code": "not_found"}))).into_response(),
        |val| wrap("print.receipt", "1", val.clone()).into_response(),
    )
}

#[derive(Deserialize)]
struct PaymentIntentInput {
    idempotency_key: String,
    amount: String,
    currency: String,
}

async fn create_payment_intent(
    State(state): State<RefState>,
    Json(req): Json<PaymentIntentInput>,
) -> impl IntoResponse {
    let receipt = {
        let mut guard = state.store.lock();
        guard
            .payment_intents
            .entry(req.idempotency_key.clone())
            .or_insert_with(|| {
                json!({
                    "intent_id": Uuid::new_v4().to_string(),
                    "idempotency_key": req.idempotency_key,
                    "amount": req.amount,
                    "currency": req.currency,
                    "status": "captured",
                })
            })
            .clone()
    };
    wrap("payment.intent", "1", receipt).into_response()
}

async fn reconcile_payments(State(state): State<RefState>) -> impl IntoResponse {
    let items: Vec<Value> = state.store.lock().payment_intents.values().cloned().collect();
    wrap(
        "payment.reconcile",
        "1",
        json!({ "count": items.len(), "items": items }),
    )
    .into_response()
}

#[derive(Deserialize)]
struct TimeseriesInput {
    meter_id: String,
    sample_id: String,
    value: i64,
    day_bucket: String,
}

async fn ingest_timeseries(State(state): State<RefState>, Json(req): Json<TimeseriesInput>) -> impl IntoResponse {
    let (dup, total_samples) = {
        let mut guard = state.store.lock();
        let list = guard.timeseries.entry(req.meter_id.clone()).or_default();
        let dup = list
            .iter()
            .any(|s| s.get("sample_id").and_then(Value::as_str) == Some(req.sample_id.as_str()));
        if !dup {
            list.push(json!({
                "sample_id": req.sample_id,
                "value": req.value,
                "day_bucket": req.day_bucket,
            }));
        }
        let total = list.len();
        drop(guard);
        (dup, total)
    };
    wrap(
        "timeseries.ingested",
        total_samples.to_string(),
        json!({ "meter_id": req.meter_id, "deduplicated": dup, "total_samples": total_samples }),
    )
    .into_response()
}

async fn get_timeseries(State(state): State<RefState>, Path(meter_id): Path<String>) -> impl IntoResponse {
    let samples = state
        .store
        .lock()
        .timeseries
        .get(&meter_id)
        .cloned()
        .unwrap_or_default();
    wrap(
        "timeseries.window",
        samples.len().to_string(),
        json!({ "meter_id": meter_id, "samples": samples }),
    )
    .into_response()
}

#[allow(clippy::print_stdout, clippy::print_stderr)]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bind_addr = args
        .windows(2)
        .find(|w| w.first().map(String::as_str) == Some("--bind"))
        .and_then(|w| w.get(1))
        .map_or("127.0.0.1:18991", String::as_str);

    let Ok(addr) = bind_addr.parse::<SocketAddr>() else {
        eprintln!("invalid --bind socket address: {bind_addr}");
        return std::process::ExitCode::FAILURE;
    };

    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/catalogs/{dataset}", get(get_catalog))
        .route("/v1/objects/{kind}/{external_id}", get(get_external_object))
        .route("/v1/payments/intents", post(create_payment_intent))
        .route("/v1/payments/reconcile", get(reconcile_payments))
        .route("/v1/print/jobs", post(create_print_job))
        .route("/v1/print/jobs/{idempotency_key}", get(get_print_job))
        .route("/v1/timeseries/ingest", post(ingest_timeseries))
        .route("/v1/timeseries/{meter_id}", get(get_timeseries))
        .with_state(RefState::default());

    let Ok(listener) = tokio::net::TcpListener::bind(addr).await else {
        eprintln!("failed to bind {addr}");
        return std::process::ExitCode::FAILURE;
    };
    println!("industry_ref_connector listening on http://{addr}");
    if let Err(err) = axum::serve(listener, app).await {
        eprintln!("server error: {err}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
