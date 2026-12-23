//! Industry services D08 through D12.
//!
//! Covers spatial versioned boundaries (`D08`), external master data (`D09`), delivery and
//! per-customer acceptance (`D10`), devices and time-series (`D11`), and tickets with SLA (`D12`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::ApiError,
    forms::types::geo::{Point2D, polygon_covers_point},
    industry::calendar_schedule::{UtcWindow, net_working_ms},
};

// ----- D08: Spatial & Versioned Boundaries ----------------------------------------------------

/// A versioned spatial boundary bound to an asset or land parcel (`D08`, `S09`, `S17`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionedBoundary {
    pub boundary_id: String,
    pub version: String,
    pub parent_boundary_version: Option<String>,
    pub geojson: Value,
    pub active: bool,
}

/// Checks whether a delivery/service polygon covers `(lon, lat)` honoring holes and outer boundary (`S09`).
#[must_use]
pub fn boundary_covers_lon_lat(boundary: &VersionedBoundary, lon: f64, lat: f64) -> bool {
    let Some(coords) = boundary.geojson.get("coordinates").and_then(Value::as_array) else {
        return false;
    };
    let mut rings: Vec<Vec<Point2D>> = Vec::with_capacity(coords.len());
    for ring_val in coords {
        let Some(pts) = ring_val.as_array() else { return false };
        let mut ring = Vec::with_capacity(pts.len());
        for pt in pts {
            let Some(arr) = pt.as_array() else { return false };
            let (Some(x), Some(y)) = (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) else {
                return false;
            };
            ring.push(Point2D { x, y });
        }
        rings.push(ring);
    }
    polygon_covers_point(&rings, Point2D { x: lon, y: lat })
}

/// Splits an active parcel into new child versions while preserving the parent version immutable
/// so historical harvest lots continue resolving to the original polygon (`S17`).
pub fn split_parcel_boundaries(
    parent: &VersionedBoundary,
    children: Vec<(String, String, Value)>,
) -> Result<Vec<VersionedBoundary>, ApiError> {
    if children.len() < 2 {
        return Err(ApiError::BadRequest(
            "parcel split requires at least 2 child polygons".into(),
        ));
    }
    // Check that no child interior sample centroid falls inside another sibling child polygon.
    let mut built = Vec::with_capacity(children.len());
    for (bid, ver, geojson) in children {
        if geojson.get("type").and_then(Value::as_str) != Some("Polygon") {
            return Err(ApiError::bad_request_coded(
                "geometry_invalid",
                "split child boundary must be a GeoJSON Polygon",
            ));
        }
        built.push(VersionedBoundary {
            boundary_id: bid,
            version: ver,
            parent_boundary_version: Some(format!("{}@{}", parent.boundary_id, parent.version)),
            geojson,
            active: true,
        });
    }
    // Verify sibling polygons have zero interior overlap (shared boundary edges are allowed).
    for i in 0..built.len() {
        let Some(child_i) = built.get(i) else { continue };
        for (j, child_j) in built.iter().enumerate() {
            if i != j && polygons_have_interior_overlap(&child_i.geojson, &child_j.geojson) {
                return Err(ApiError::conflict_coded(
                    "boundary_overlap",
                    "split child boundaries must not overlap",
                    None,
                ));
            }
        }
    }
    Ok(built)
}

fn exterior_ring_points(geojson: &Value) -> Option<Vec<Point2D>> {
    let ring = geojson.get("coordinates")?.as_array()?.first()?.as_array()?;
    if ring.len() < 4 {
        return None;
    }
    let mut pts = Vec::with_capacity(ring.len());
    for pt in ring {
        let arr = pt.as_array()?;
        pts.push(Point2D {
            x: arr.first()?.as_f64()?,
            y: arr.get(1)?.as_f64()?,
        });
    }
    Some(pts)
}

fn point_strictly_inside_ring(ring: &[Point2D], p: Point2D) -> bool {
    if ring.len() < 4 {
        return false;
    }
    let eps = 1e-9;
    let mut inside = false;
    for pair in ring.windows(2) {
        let [a, b] = *pair else { continue };
        // On-boundary points are NOT strictly inside.
        let cross = (p.y - a.y).mul_add(b.x - a.x, -(p.x - a.x) * (b.y - a.y));
        if cross.abs() <= eps
            && p.x >= a.x.min(b.x) - eps
            && p.x <= a.x.max(b.x) + eps
            && p.y >= a.y.min(b.y) - eps
            && p.y <= a.y.max(b.y) + eps
        {
            return false;
        }
        let intersects = ((a.y > p.y) != (b.y > p.y)) && (p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x);
        if intersects {
            inside = !inside;
        }
    }
    inside
}

fn segments_properly_intersect(a: Point2D, b: Point2D, c: Point2D, d: Point2D) -> bool {
    let orient = |p: Point2D, q: Point2D, r: Point2D| (q.x - p.x).mul_add(r.y - p.y, -(q.y - p.y) * (r.x - p.x));
    let eps = 1e-9;
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    ((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps)) && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))
}

fn polygons_have_interior_overlap(a_geo: &Value, b_geo: &Value) -> bool {
    let (Some(ra), Some(rb)) = (exterior_ring_points(a_geo), exterior_ring_points(b_geo)) else {
        return false;
    };
    // 1. Check centroid of A strictly inside B
    if let Some(c) = exterior_centroid(a_geo)
        && point_strictly_inside_ring(&rb, c)
    {
        return true;
    }
    // 2. Check any vertex or edge midpoint of A strictly inside B
    for pair in ra.windows(2) {
        let [p0, p1] = *pair else { continue };
        let mid = Point2D {
            x: f64::midpoint(p0.x, p1.x),
            y: f64::midpoint(p0.y, p1.y),
        };
        if point_strictly_inside_ring(&rb, p0) || point_strictly_inside_ring(&rb, mid) {
            return true;
        }
    }
    // 3. Check any proper edge crossing between A and B
    for ea in ra.windows(2) {
        let [a0, a1] = *ea else { continue };
        for eb in rb.windows(2) {
            let [b0, b1] = *eb else { continue };
            if segments_properly_intersect(a0, a1, b0, b1) {
                return true;
            }
        }
    }
    false
}

fn exterior_centroid(geojson: &Value) -> Option<Point2D> {
    let ring = geojson.get("coordinates")?.as_array()?.first()?.as_array()?;
    if ring.len() < 4 {
        return None;
    }
    let count = ring.len() - 1;
    let mut sx = 0.0;
    let mut sy = 0.0;
    for pt in ring.iter().take(count) {
        let arr = pt.as_array()?;
        sx += arr.first()?.as_f64()?;
        sy += arr.get(1)?.as_f64()?;
    }
    #[allow(clippy::cast_precision_loss)]
    Some(Point2D {
        x: sx / (count as f64),
        y: sy / (count as f64),
    })
}

// ----- D09: External Master Data & Credential Isolation ---------------------------------------

/// Canonical tenant+connection-scoped external identity (`D09`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ScopedExternalKey {
    pub connection: String,
    pub kind: String,
    pub external_id: String,
}

/// Projects an external object reference respecting revocation (revoked credentials never leak
/// historical sensitive labels!).
#[must_use]
pub fn project_external_label(
    connection_active: bool,
    credential_valid: bool,
    allow_cached_label_when_disconnected: bool,
    cached_label: &str,
) -> Option<String> {
    if !credential_valid {
        return None;
    }
    if connection_active || allow_cached_label_when_disconnected {
        Some(cached_label.to_string())
    } else {
        None
    }
}

// ----- D10: Delivery, Per-Customer Acceptance & Revision Binding ------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptanceDecision {
    pub release_id: String,
    pub customer_id: String,
    pub document_revision: String,
    pub approver_id: String,
    pub decision: String, // "accepted" | "rejected"
}

/// Evaluates whether a new decision is valid and independent per `(release_id, customer_id, document_revision)` (`S01`, `S03`, `S10`).
///
/// Old decisions are immutable; uploading a new `document_revision` requires fresh acceptance
/// without mutating or deleting prior decisions.
pub fn record_acceptance_decision(
    history: &mut Vec<AcceptanceDecision>,
    incoming: AcceptanceDecision,
    authorized_approvers: &BTreeSet<String>,
) -> Result<bool, ApiError> {
    if !authorized_approvers.contains(&incoming.approver_id) {
        return Err(ApiError::Forbidden(
            "actor is not an authorized approver for this delivery milestone".into(),
        ));
    }
    if !matches!(incoming.decision.as_str(), "accepted" | "rejected") {
        return Err(ApiError::BadRequest("decision must be accepted or rejected".into()));
    }
    if history.iter().any(|d| {
        d.release_id == incoming.release_id
            && d.customer_id == incoming.customer_id
            && d.document_revision == incoming.document_revision
    }) {
        return Err(ApiError::conflict_coded(
            "decision_immutable",
            "an acceptance decision for this customer and document revision already exists",
            None,
        ));
    }
    let needs_rework = incoming.decision == "rejected";
    history.push(incoming);
    Ok(needs_rework)
}

// ----- D11: Devices, Meters & Time-Series Window Recompute ------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MeterSample {
    pub sample_id: String,
    pub meter_segment: u32,
    pub day_bucket: String,
    pub cumulative_reading: i64,
    pub baseline: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MeterDaySummary {
    pub day_bucket: String,
    pub revision: u32,
    pub net_delta: i64,
    pub seen_samples: BTreeSet<String>,
    pub alert_ticket_created: bool,
}

/// Ingests an out-of-order, duplicate, or late sample into its specific day bucket (`D11`, `S07`, `S18`).
///
/// - Duplicate `sample_id` is a no-op (does not bump revision or duplicate alerts).
/// - Late/out-of-order samples recompute ONLY their own `day_bucket` and increment `revision`.
/// - Meter replacement (`meter_segment`) computes delta cleanly from the segment's baseline.
/// - Returns `true` ONLY the first time an alert threshold is crossed for that bucket.
pub fn ingest_meter_sample(
    summaries: &mut BTreeMap<String, MeterDaySummary>,
    all_samples: &mut BTreeMap<String, Vec<MeterSample>>,
    sample: MeterSample,
    alert_threshold: i64,
) -> bool {
    let summary = summaries
        .entry(sample.day_bucket.clone())
        .or_insert_with(|| MeterDaySummary {
            day_bucket: sample.day_bucket.clone(),
            ..MeterDaySummary::default()
        });
    if !summary.seen_samples.insert(sample.sample_id.clone()) {
        return false;
    }
    let bucket_samples = all_samples.entry(sample.day_bucket.clone()).or_default();
    bucket_samples.push(sample);

    // Recompute exact segmented sum for this day bucket only: for each meter_segment,
    // contribution = max(cumulative_reading) - baseline (non-negative).
    let mut per_segment: BTreeMap<u32, (i64, i64)> = BTreeMap::new();
    for s in bucket_samples.iter() {
        let entry = per_segment
            .entry(s.meter_segment)
            .or_insert((s.baseline, s.cumulative_reading));
        if s.cumulative_reading > entry.1 {
            entry.1 = s.cumulative_reading;
        }
    }
    summary.net_delta = per_segment.values().map(|(base, max_r)| (*max_r - *base).max(0)).sum();
    summary.revision += 1;

    if summary.net_delta >= alert_threshold && !summary.alert_ticket_created {
        summary.alert_ticket_created = true;
        true
    } else {
        false
    }
}

// ----- D12: Controlled Ticket State Machine & Calendar-Bound SLA ------------------------------

/// Validates a controlled service-ticket transition (`D12`, `S02`).
///
/// Refuses jumping to `resolved` without a non-empty `resolution` field, and refuses transitions
/// out of terminal states (`closed`).
pub fn validate_ticket_transition(current_status: &str, target_status: &str, values: &Value) -> Result<(), ApiError> {
    if current_status == "closed" && target_status != "closed" {
        return Err(ApiError::conflict_coded(
            "terminal_state",
            "cannot transition out of terminal state `closed`",
            None,
        ));
    }
    let allowed = match current_status {
        "open" => matches!(target_status, "in_progress" | "paused" | "resolved"),
        "in_progress" => matches!(target_status, "paused" | "resolved" | "escalated"),
        "paused" => matches!(target_status, "in_progress" | "resolved"),
        "escalated" => matches!(target_status, "in_progress" | "resolved"),
        "resolved" => matches!(target_status, "closed" | "in_progress"),
        "closed" => target_status == "closed",
        _ => false,
    };
    if !allowed {
        return Err(ApiError::conflict_coded(
            "invalid_transition",
            format!("transition `{current_status}` -> `{target_status}` is forbidden"),
            None,
        ));
    }
    if target_status == "resolved" {
        let has_resolution = values
            .get("resolution")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !has_resolution {
            return Err(ApiError::bad_request_coded(
                "required",
                "transitioning to `resolved` requires a non-empty `resolution`",
            ));
        }
    }
    Ok(())
}

/// Evaluates SLA breach against working calendar exclusions (`D03` + `D12`, `S02`), firing escalation once.
#[must_use]
pub fn evaluate_sla_escalation(
    span: UtcWindow,
    non_working_exclusions: &[UtcWindow],
    sla_budget_ms: i64,
    already_escalated: bool,
) -> (i64, bool) {
    let elapsed = net_working_ms(span, non_working_exclusions);
    let should_escalate = elapsed > sla_budget_ms && !already_escalated;
    (elapsed, should_escalate)
}
