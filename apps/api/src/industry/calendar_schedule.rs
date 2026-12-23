//! Industry services D03 (Timezone & Business Calendar) and D04 (Resources & Scheduling).

use std::collections::BTreeMap;

use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::ApiError;

// ----- D03: Timezone & Business Calendar ------------------------------------------------------

/// Half-open UTC epoch millisecond interval `[start_ms, end_ms)`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct UtcWindow {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl UtcWindow {
    pub fn new(start_ms: i64, end_ms: i64) -> Result<Self, ApiError> {
        if end_ms <= start_ms {
            return Err(ApiError::bad_request_coded(
                "range_order",
                "window end_ms must be strictly greater than start_ms",
            ));
        }
        Ok(Self { start_ms, end_ms })
    }

    #[must_use]
    pub const fn duration_ms(self) -> i64 {
        self.end_ms - self.start_ms
    }

    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        self.start_ms < other.end_ms && other.start_ms < self.end_ms
    }

    #[must_use]
    pub fn intersect(self, other: Self) -> Option<Self> {
        let s = self.start_ms.max(other.start_ms);
        let e = self.end_ms.min(other.end_ms);
        (e > s).then_some(Self { start_ms: s, end_ms: e })
    }
}

/// Merges overlapping or adjacent half-open UTC intervals into minimal sorted spans.
#[must_use]
pub fn merge_windows(mut windows: Vec<UtcWindow>) -> Vec<UtcWindow> {
    if windows.is_empty() {
        return Vec::new();
    }
    windows.sort_unstable();
    let mut merged: Vec<UtcWindow> = Vec::with_capacity(windows.len());
    for w in windows {
        if let Some(last) = merged.last_mut()
            && w.start_ms <= last.end_ms
        {
            last.end_ms = last.end_ms.max(w.end_ms);
            continue;
        }
        merged.push(w);
    }
    merged
}

/// Subtracts breaks, holidays, or downtime `exclusions` from a work/SLA `span`, returning net
/// active windows and exact total active milliseconds (`D03`, `S02`, `S07`, `S13`).
///
/// Computed strictly on UTC instant endpoints bound to `calendar_revision`, so changing a user's
/// display timezone never alters approved work or SLA hours.
#[must_use]
pub fn net_working_ms(span: UtcWindow, exclusions: &[UtcWindow]) -> i64 {
    let merged_ex = merge_windows(exclusions.to_vec());
    let mut cursor = span.start_ms;
    let mut active_ms = 0_i64;
    for ex in merged_ex {
        if ex.end_ms <= cursor {
            continue;
        }
        if ex.start_ms >= span.end_ms {
            break;
        }
        if ex.start_ms > cursor {
            active_ms += ex.start_ms - cursor;
        }
        cursor = cursor.max(ex.end_ms.min(span.end_ms));
    }
    if cursor < span.end_ms {
        active_ms += span.end_ms - cursor;
    }
    active_ms
}

/// Expands a reservation window by cleaning/setup buffers (in milliseconds) before overlap checks (`S12`).
pub fn expand_with_buffer(span: UtcWindow, pre_buffer_ms: i64, post_buffer_ms: i64) -> Result<UtcWindow, ApiError> {
    if pre_buffer_ms < 0 || post_buffer_ms < 0 {
        return Err(ApiError::bad_request_coded(
            "duration_bounds",
            "buffer durations must be non-negative",
        ));
    }
    let start = span
        .start_ms
        .checked_sub(pre_buffer_ms)
        .ok_or_else(|| ApiError::bad_request_coded("duration_bounds", "start overflow"))?;
    let end = span
        .end_ms
        .checked_add(post_buffer_ms)
        .ok_or_else(|| ApiError::bad_request_coded("duration_bounds", "end overflow"))?;
    UtcWindow::new(start, end)
}

// ----- D04: Resource Occupancy & Concurrency-Safe Reservations --------------------------------

/// Computes the exact peak concurrent units across `[start_ms, end_ms)` allocations.
///
/// At identical timestamps, **releases (`-units`) are processed before acquisitions (`+units`)**
/// so back-to-back intervals `[20:00, 22:00)` and `[22:00, 24:00)` cleanly share the boundary
/// without inflating peak occupancy (`§4.1`, `S12`).
#[must_use]
pub fn compute_peak_occupancy(allocations: &[(UtcWindow, i32)]) -> i32 {
    // Keyed by timestamp; value is `(total_releases, total_acquisitions)`.
    let mut events: BTreeMap<i64, (i32, i32)> = BTreeMap::new();
    for (win, units) in allocations {
        if *units <= 0 || win.end_ms <= win.start_ms {
            continue;
        }
        events.entry(win.start_ms).or_default().1 += *units;
        events.entry(win.end_ms).or_default().0 += *units;
    }
    let mut current = 0_i32;
    let mut peak = 0_i32;
    for (_ts, (releases, acquires)) in events {
        current -= releases;
        current += acquires;
        if current > peak {
            peak = current;
        }
    }
    peak
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReservationResult {
    pub reservation_id: Uuid,
    pub pool: String,
    pub resource_id: String,
    pub status: String,
    pub units: i32,
}

/// Atomically reserves `units` on `(pool, resource_id)` over `[start_utc, end_utc)` in PG.
///
/// Locks the target `industry_resources` row `FOR UPDATE`, sweeps all active non-expired
/// reservations overlapping the requested window, checks peak occupancy against `capacity`,
/// and honors `idempotency_key` replay.
#[allow(clippy::too_many_arguments)]
pub async fn reserve_resource_tx(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    pool: &str,
    resource_id: &str,
    start_utc: &str,
    end_utc: &str,
    units: i32,
    status: &str,
    expires_at: Option<&str>,
    business_ref: &str,
    record_id: Option<Uuid>,
    idempotency_key: &str,
    actor_id: Option<Uuid>,
) -> Result<ReservationResult, ApiError> {
    if units <= 0 {
        return Err(ApiError::bad_request_coded("duration_bounds", "units must be >= 1"));
    }
    if !matches!(status, "held" | "confirmed") {
        return Err(ApiError::BadRequest(
            "reservation status must be held or confirmed".into(),
        ));
    }

    // Check idempotency first.
    if let Some(existing) = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id, pool, resource_id, status, units FROM industry_reservations \
             WHERE workspace_id = $1 AND project_id = $2 AND idempotency_key = $3",
            vec![workspace_id.into(), project_id.into(), idempotency_key.into()],
        ))
        .await?
    {
        return Ok(ReservationResult {
            reservation_id: existing.try_get("", "id")?,
            pool: existing.try_get("", "pool")?,
            resource_id: existing.try_get("", "resource_id")?,
            status: existing.try_get("", "status")?,
            units: existing.try_get("", "units")?,
        });
    }

    // Lock the resource row exclusively so concurrent holds/confirms serialize cleanly.
    let res_row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id, capacity, active
            FROM industry_resources
            WHERE workspace_id = $1
              AND (project_id IS NULL OR project_id = $2)
              AND pool = $3 AND resource_id = $4
            ORDER BY project_id DESC NULLS LAST
            LIMIT 1
            FOR UPDATE
            ",
            vec![workspace_id.into(), project_id.into(), pool.into(), resource_id.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::bad_request_coded("reference_unavailable", "resource not found"))?;

    let resource_pk: Uuid = res_row.try_get("", "id")?;
    let capacity: i32 = res_row.try_get("", "capacity")?;
    let active: bool = res_row.try_get("", "active")?;
    if !active {
        return Err(ApiError::conflict_coded(
            "resource_inactive",
            "cannot reserve an inactive resource",
            None,
        ));
    }

    // Expire stale holds on this resource atomically before sweeping occupancy.
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE industry_reservations SET status = 'expired', updated_at = now() \
         WHERE resource_pk = $1 AND status = 'held' AND expires_at IS NOT NULL AND expires_at <= now()",
        vec![resource_pk.into()],
    ))
    .await?;

    let span_str = format!("[{start_utc},{end_utc})");
    let overlap_rows = tx
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT (EXTRACT(EPOCH FROM lower(ts_span)) * 1000)::bigint AS s_ms,
                   (EXTRACT(EPOCH FROM upper(ts_span)) * 1000)::bigint AS e_ms,
                   units
            FROM industry_reservations
            WHERE resource_pk = $1
              AND status IN ('held', 'confirmed')
              AND ts_span && $2::tstzrange
            ",
            vec![resource_pk.into(), span_str.clone().into()],
        ))
        .await?;

    let req_bounds = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT (EXTRACT(EPOCH FROM lower($1::tstzrange)) * 1000)::bigint AS s_ms, \
                    (EXTRACT(EPOCH FROM upper($1::tstzrange)) * 1000)::bigint AS e_ms",
            vec![span_str.clone().into()],
        ))
        .await?
        .ok_or_else(|| ApiError::bad_request_coded("range_order", "invalid reservation interval"))?;

    let req_s: i64 = req_bounds.try_get("", "s_ms")?;
    let req_e: i64 = req_bounds.try_get("", "e_ms")?;
    let req_win = UtcWindow::new(req_s, req_e)?;

    let mut allocations = Vec::with_capacity(overlap_rows.len() + 1);
    for row in overlap_rows {
        let s: i64 = row.try_get("", "s_ms")?;
        let e: i64 = row.try_get("", "e_ms")?;
        let u: i32 = row.try_get("", "units")?;
        if let Ok(w) = UtcWindow::new(s, e) {
            allocations.push((w, u));
        }
    }
    allocations.push((req_win, units));

    let peak = compute_peak_occupancy(&allocations);
    if peak > capacity {
        return Err(ApiError::conflict_coded(
            "resource_conflict",
            "requested reservation exceeds resource capacity for this window",
            None,
        ));
    }

    let reservation_id = Uuid::new_v4();
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO industry_reservations (
            id, workspace_id, project_id, resource_pk, pool, resource_id,
            ts_span, units, status, expires_at, business_ref, record_id, idempotency_key, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7::tstzrange, $8, $9, $10::timestamptz, $11, $12, $13, $14)
        ",
        vec![
            reservation_id.into(),
            workspace_id.into(),
            project_id.into(),
            resource_pk.into(),
            pool.into(),
            resource_id.into(),
            span_str.into(),
            units.into(),
            status.into(),
            expires_at.map(str::to_string).into(),
            business_ref.into(),
            record_id.into(),
            idempotency_key.into(),
            actor_id.into(),
        ],
    ))
    .await?;

    Ok(ReservationResult {
        reservation_id,
        pool: pool.to_string(),
        resource_id: resource_id.to_string(),
        status: status.to_string(),
        units,
    })
}

/// Idempotently releases or cancels a reservation (calling twice succeeds without double-release).
pub async fn release_reservation_tx(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    reservation_id: Uuid,
    target_status: &str,
) -> Result<String, ApiError> {
    if !matches!(target_status, "released" | "cancelled") {
        return Err(ApiError::BadRequest(
            "target status must be released or cancelled".into(),
        ));
    }
    let row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT status FROM industry_reservations WHERE id = $1 AND workspace_id = $2 AND project_id = $3 FOR UPDATE",
            vec![reservation_id.into(), workspace_id.into(), project_id.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("reservation not found".into()))?;
    let current: String = row.try_get("", "status")?;
    if current == "released" || current == "cancelled" || current == "expired" {
        return Ok(current);
    }
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE industry_reservations SET status = $2, updated_at = now() WHERE id = $1",
        vec![reservation_id.into(), target_status.into()],
    ))
    .await?;
    Ok(target_status.to_string())
}
