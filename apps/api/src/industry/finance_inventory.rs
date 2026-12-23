//! Industry services D05 (Quotes, Expenses & Journal Postings), D06 (Inventory, Lots & Lineage),
//! and D07 (Payments, Reconciliation & Station Print Dispatch).

use std::collections::BTreeMap;
use std::str::FromStr;

use rust_decimal::{Decimal, RoundingStrategy};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{enterprise::currency::minor_unit_precision, error::ApiError};

// ----- D05: Immutable Quotes, Balanced Journal Postings & Allocation --------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostingLineInput {
    pub account_code: String,
    pub currency: String,
    pub debit: String,
    pub credit: String,
    pub base_currency: String,
    pub base_debit: String,
    pub base_credit: String,
    #[serde(default)]
    pub quote_code: Option<String>,
}

/// Validates double-entry balance per original currency AND per base currency (`D05`).
pub fn validate_balanced_posting_lines(lines: &[PostingLineInput]) -> Result<(), ApiError> {
    if lines.len() < 2 {
        return Err(ApiError::bad_request_coded(
            "posting_unbalanced",
            "journal posting requires at least 2 lines",
        ));
    }
    let mut orig_net: BTreeMap<&str, Decimal> = BTreeMap::new();
    let mut base_net: BTreeMap<&str, Decimal> = BTreeMap::new();
    for line in lines {
        let d = Decimal::from_str(&line.debit)
            .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid debit"))?;
        let c = Decimal::from_str(&line.credit)
            .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid credit"))?;
        let bd = Decimal::from_str(&line.base_debit)
            .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid base_debit"))?;
        let bc = Decimal::from_str(&line.base_credit)
            .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid base_credit"))?;
        if d.is_sign_negative() || c.is_sign_negative() || bd.is_sign_negative() || bc.is_sign_negative() {
            return Err(ApiError::bad_request_coded(
                "decimal_invalid",
                "posting amounts must be non-negative",
            ));
        }
        if !((d > Decimal::ZERO && c.is_zero()) || (c > Decimal::ZERO && d.is_zero())) {
            return Err(ApiError::bad_request_coded(
                "posting_unbalanced",
                "each line must have strictly one positive side (debit or credit)",
            ));
        }
        *orig_net.entry(line.currency.as_str()).or_insert(Decimal::ZERO) += d - c;
        *base_net.entry(line.base_currency.as_str()).or_insert(Decimal::ZERO) += bd - bc;
    }
    for (cur, net) in orig_net {
        if !net.is_zero() {
            return Err(ApiError::bad_request_coded(
                "posting_unbalanced",
                format!("original currency `{cur}` is unbalanced by {net}"),
            ));
        }
    }
    for (cur, net) in base_net {
        if !net.is_zero() {
            return Err(ApiError::bad_request_coded(
                "posting_unbalanced",
                format!("base currency `{cur}` is unbalanced by {net}"),
            ));
        }
    }
    Ok(())
}

/// Proportionally allocates `total_decimal` across `ratios` (summing to 1) at `currency` minor
/// units using `half_up`, assigning any rounding remainder deterministically to the last line (`S11`).
pub fn allocate_by_ratios(total_decimal: &str, currency: &str, ratios: &[&str]) -> Result<Vec<String>, ApiError> {
    if ratios.is_empty() {
        return Err(ApiError::BadRequest("allocation ratios must not be empty".into()));
    }
    let scale = minor_unit_precision(currency)?;
    let total = Decimal::from_str(total_decimal)
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid total decimal"))?;
    let parsed_ratios: Vec<Decimal> = ratios
        .iter()
        .map(|r| Decimal::from_str(r).map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid ratio")))
        .collect::<Result<_, _>>()?;
    let ratio_sum: Decimal = parsed_ratios.iter().copied().sum();
    if ratio_sum <= Decimal::ZERO {
        return Err(ApiError::bad_request_coded(
            "ratio_bounds",
            "allocation ratios must sum to > 0",
        ));
    }

    let mut out = Vec::with_capacity(parsed_ratios.len());
    let mut allocated = Decimal::ZERO;
    for (idx, r) in parsed_ratios.iter().enumerate() {
        let share = if idx + 1 == parsed_ratios.len() {
            total - allocated
        } else {
            let exact = total * (*r) / ratio_sum;
            let rounded = exact.round_dp_with_strategy(scale, RoundingStrategy::MidpointAwayFromZero);
            allocated += rounded;
            rounded
        };
        out.push(format!("{share:.prec$}", prec = scale as usize));
    }
    Ok(out)
}

/// Posts a balanced immutable journal entry group and rejects duplicate `source_event` (`D05`, `S15`).
#[allow(clippy::too_many_arguments)]
pub async fn post_journal_entry_tx(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    journal_key: &str,
    posting_group: &str,
    source_event: &str,
    posted_at: &str,
    record_id: Option<Uuid>,
    lines: &[PostingLineInput],
    actor_id: Option<Uuid>,
) -> Result<Vec<Uuid>, ApiError> {
    validate_balanced_posting_lines(lines)?;

    let existing = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM industry_postings WHERE workspace_id = $1 AND project_id = $2 AND source_event = $3 LIMIT 1",
            vec![workspace_id.into(), project_id.into(), source_event.into()],
        ))
        .await?;
    if existing.is_some() {
        return Err(ApiError::conflict_coded(
            "posting_immutable",
            "journal entry for this source_event has already been posted",
            None,
        ));
    }

    let mut ids = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let id = Uuid::new_v4();
        let line_no = i32::try_from(idx + 1).map_err(|_| ApiError::Internal)?;
        tx.execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            INSERT INTO industry_postings (
                id, workspace_id, project_id, journal_key, posting_group, line_no,
                account_code, currency, debit, credit, base_currency, base_debit, base_credit,
                quote_code, source_event, record_id, posted_at, actor_id
            )
            VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9::numeric, $10::numeric, $11, $12::numeric, $13::numeric,
                $14, $15, $16, $17::timestamptz, $18
            )
            ",
            vec![
                id.into(),
                workspace_id.into(),
                project_id.into(),
                journal_key.into(),
                posting_group.into(),
                line_no.into(),
                line.account_code.clone().into(),
                line.currency.to_ascii_uppercase().into(),
                line.debit.clone().into(),
                line.credit.clone().into(),
                line.base_currency.to_ascii_uppercase().into(),
                line.base_debit.clone().into(),
                line.base_credit.clone().into(),
                line.quote_code.clone().into(),
                source_event.into(),
                record_id.into(),
                posted_at.into(),
                actor_id.into(),
            ],
        ))
        .await?;
        ids.push(id);
    }
    Ok(ids)
}

/// Reverses a posted journal group once, linking every reversal line via `reversal_of` (`S15`).
#[allow(clippy::too_many_arguments)]
pub async fn reverse_journal_group_tx(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    original_posting_group: &str,
    reversal_source_event: &str,
    posted_at: &str,
    actor_id: Option<Uuid>,
) -> Result<Vec<Uuid>, ApiError> {
    let originals = tx
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id, journal_key, line_no, account_code, currency,
                   debit::text AS debit, credit::text AS credit,
                   base_currency, base_debit::text AS base_debit, base_credit::text AS base_credit,
                   quote_code, record_id
            FROM industry_postings
            WHERE workspace_id = $1 AND project_id = $2 AND posting_group = $3 AND reversal_of IS NULL
            ORDER BY line_no ASC
            FOR UPDATE
            ",
            vec![workspace_id.into(), project_id.into(), original_posting_group.into()],
        ))
        .await?;
    if originals.is_empty() {
        return Err(ApiError::NotFound("original posting group not found".into()));
    }

    // Refuse duplicate reversal of any line in the original group!
    let orig_ids: Vec<Uuid> = originals
        .iter()
        .map(|r| r.try_get::<Uuid>("", "id"))
        .collect::<Result<_, _>>()?;
    let already_reversed = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM industry_postings WHERE reversal_of = ANY($1) LIMIT 1",
            vec![orig_ids.into()],
        ))
        .await?;
    if already_reversed.is_some() {
        return Err(ApiError::conflict_coded(
            "posting_immutable",
            "posting group has already been reversed",
            None,
        ));
    }

    let rev_group = format!("{original_posting_group}:rev");
    let mut created = Vec::with_capacity(originals.len());
    for row in originals {
        let orig_id: Uuid = row.try_get("", "id")?;
        let journal_key: String = row.try_get("", "journal_key")?;
        let line_no: i32 = row.try_get("", "line_no")?;
        let account_code: String = row.try_get("", "account_code")?;
        let currency: String = row.try_get("", "currency")?;
        let debit: String = row.try_get("", "debit")?;
        let credit: String = row.try_get("", "credit")?;
        let base_currency: String = row.try_get("", "base_currency")?;
        let base_debit: String = row.try_get("", "base_debit")?;
        let base_credit: String = row.try_get("", "base_credit")?;
        let quote_code: Option<String> = row.try_get("", "quote_code")?;
        let record_id: Option<Uuid> = row.try_get("", "record_id")?;

        let rev_id = Uuid::new_v4();
        tx.execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            INSERT INTO industry_postings (
                id, workspace_id, project_id, journal_key, posting_group, line_no,
                account_code, currency, debit, credit, base_currency, base_debit, base_credit,
                quote_code, source_event, reversal_of, record_id, posted_at, actor_id
            )
            VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9::numeric, $10::numeric, $11, $12::numeric, $13::numeric,
                $14, $15, $16, $17, $18::timestamptz, $19
            )
            ",
            vec![
                rev_id.into(),
                workspace_id.into(),
                project_id.into(),
                journal_key.into(),
                rev_group.clone().into(),
                line_no.into(),
                account_code.into(),
                currency.into(),
                // Swap debit <-> credit for exact mirror reversal!
                credit.into(),
                debit.into(),
                base_currency.into(),
                base_credit.into(),
                base_debit.into(),
                quote_code.into(),
                reversal_source_event.into(),
                orig_id.into(),
                record_id.into(),
                posted_at.into(),
                actor_id.into(),
            ],
        ))
        .await?;
        created.push(rev_id);
    }
    Ok(created)
}

// ----- D06: Inventory, Lots & Lineage ---------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockBalanceSnapshot {
    pub balance_id: Uuid,
    pub on_hand: String,
    pub reserved: String,
    pub available: String,
    pub unit: String,
}

/// Executes an atomic row-locked stock movement (`receive`, `reserve`, `release`, `issue`, `adjust`)
/// with strict idempotency on `(workspace_id, project_id, source_event, line_no)` (`D06`, `S04`, `S08`).
#[allow(clippy::too_many_arguments)]
pub async fn apply_stock_movement_tx(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    account_key: &str,
    sub_key: &str,
    lot_key: &str,
    unit: &str,
    movement_kind: &str,
    quantity_decimal: &str,
    source_event: &str,
    record_id: Option<Uuid>,
    actor_id: Option<Uuid>,
) -> Result<StockBalanceSnapshot, ApiError> {
    let qty = Decimal::from_str(quantity_decimal.trim())
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid movement quantity"))?;
    if qty <= Decimal::ZERO {
        return Err(ApiError::bad_request_coded(
            "decimal_invalid",
            "movement quantity must be > 0",
        ));
    }

    // Ensure balance row exists before locking `FOR UPDATE`.
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO industry_balances (workspace_id, project_id, ledger_kind, account_key, sub_key, lot_key, unit)
        VALUES ($1, $2, 'inventory', $3, $4, $5, $6)
        ON CONFLICT (workspace_id, project_id, ledger_kind, account_key, sub_key, lot_key, unit) DO NOTHING
        ",
        vec![
            workspace_id.into(),
            project_id.into(),
            account_key.into(),
            sub_key.into(),
            lot_key.into(),
            unit.into(),
        ],
    ))
    .await?;

    let bal_row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id, on_hand::text AS on_hand, reserved::text AS reserved, available::text AS available
            FROM industry_balances
            WHERE workspace_id = $1 AND project_id = $2 AND ledger_kind = 'inventory'
              AND account_key = $3 AND sub_key = $4 AND lot_key = $5 AND unit = $6
            FOR UPDATE
            ",
            vec![
                workspace_id.into(),
                project_id.into(),
                account_key.into(),
                sub_key.into(),
                lot_key.into(),
                unit.into(),
            ],
        ))
        .await?
        .ok_or(ApiError::Internal)?;

    let balance_id: Uuid = bal_row.try_get("", "id")?;
    let on_hand = Decimal::from_str(&bal_row.try_get::<String>("", "on_hand")?).map_err(|_| ApiError::Internal)?;
    let reserved = Decimal::from_str(&bal_row.try_get::<String>("", "reserved")?).map_err(|_| ApiError::Internal)?;

    // Idempotent replay check: cancelling/releasing twice with the same source_event returns current balance without double-mutating!
    let prior_mv = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM industry_movements WHERE workspace_id = $1 AND project_id = $2 AND source_event = $3 AND line_no = 1",
            vec![workspace_id.into(), project_id.into(), source_event.into()],
        ))
        .await?;
    if prior_mv.is_some() {
        return Ok(StockBalanceSnapshot {
            balance_id,
            on_hand: on_hand.normalize().to_string(),
            reserved: reserved.normalize().to_string(),
            available: (on_hand - reserved).normalize().to_string(),
            unit: unit.to_string(),
        });
    }

    let (delta_on_hand, delta_reserved) = match movement_kind {
        "receive" => (qty, Decimal::ZERO),
        "reserve" => {
            if on_hand - reserved < qty {
                return Err(ApiError::conflict_coded(
                    "stock_insufficient",
                    "available stock is insufficient for reservation",
                    None,
                ));
            }
            (Decimal::ZERO, qty)
        }
        "release" => {
            if reserved < qty {
                return Err(ApiError::conflict_coded(
                    "stock_insufficient",
                    "reserved stock is smaller than release quantity",
                    None,
                ));
            }
            (Decimal::ZERO, -qty)
        }
        "issue" => {
            if on_hand < qty {
                return Err(ApiError::conflict_coded(
                    "stock_insufficient",
                    "on_hand stock is insufficient for issue",
                    None,
                ));
            }
            let unreserve = reserved.min(qty);
            (-qty, -unreserve)
        }
        _ => {
            return Err(ApiError::BadRequest(format!(
                "unsupported movement kind `{movement_kind}`"
            )));
        }
    };

    let next_on_hand = on_hand + delta_on_hand;
    let next_reserved = reserved + delta_reserved;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO industry_movements (
            workspace_id, project_id, balance_id, movement_kind, line_no, unit,
            delta_on_hand, delta_reserved, source_event, record_id, actor_id
        )
        VALUES ($1, $2, $3, $4, 1, $5, $6::numeric, $7::numeric, $8, $9, $10)
        ",
        vec![
            workspace_id.into(),
            project_id.into(),
            balance_id.into(),
            movement_kind.into(),
            unit.into(),
            delta_on_hand.normalize().to_string().into(),
            delta_reserved.normalize().to_string().into(),
            source_event.into(),
            record_id.into(),
            actor_id.into(),
        ],
    ))
    .await?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE industry_balances SET on_hand = $2::numeric, reserved = $3::numeric, version = version + 1, updated_at = now() WHERE id = $1",
        vec![
            balance_id.into(),
            next_on_hand.normalize().to_string().into(),
            next_reserved.normalize().to_string().into(),
        ],
    ))
    .await?;

    Ok(StockBalanceSnapshot {
        balance_id,
        on_hand: next_on_hand.normalize().to_string(),
        reserved: next_reserved.normalize().to_string(),
        available: (next_on_hand - next_reserved).normalize().to_string(),
        unit: unit.to_string(),
    })
}

// ----- D07: Payments, Reconciliation & Kitchen/Station Print Dispatch -------------------------

/// Evaluates refund eligibility strictly against captured amount (`total_refunded + amount <= captured`, `S04`).
pub fn validate_refund_cap(
    captured_decimal: &str,
    already_refunded_decimal: &str,
    requested_refund_decimal: &str,
    expected_currency: &str,
    actual_currency: &str,
) -> Result<String, ApiError> {
    if !expected_currency.eq_ignore_ascii_case(actual_currency) {
        return Err(ApiError::bad_request_coded(
            "currency_mismatch",
            "refund currency does not match captured payment currency",
        ));
    }
    let cap = Decimal::from_str(captured_decimal)
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid captured amount"))?;
    let prior = Decimal::from_str(already_refunded_decimal)
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid prior refund amount"))?;
    let req = Decimal::from_str(requested_refund_decimal)
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid refund amount"))?;
    if req <= Decimal::ZERO {
        return Err(ApiError::bad_request_coded(
            "decimal_invalid",
            "refund amount must be positive",
        ));
    }
    let next_total = prior
        .checked_add(req)
        .ok_or_else(|| ApiError::bad_request_coded("precision_loss", "refund sum overflow"))?;
    if next_total > cap {
        return Err(ApiError::conflict_coded(
            "refund_exceeds_captured",
            "cumulative refunds cannot exceed captured payment amount",
            None,
        ));
    }
    let scale = minor_unit_precision(expected_currency)?;
    Ok(format!(
        "{:.prec$}",
        next_total.round_dp_with_strategy(scale, RoundingStrategy::MidpointAwayFromZero),
        prec = scale as usize
    ))
}

/// Computes weighted line total (`qty * unit_price`) rounded `half_up` to currency precision (`S05`: `0.75 * 18.90 = 14.18`).
pub fn compute_weighed_line_total(
    qty_decimal: &str,
    unit_price_decimal: &str,
    currency: &str,
) -> Result<String, ApiError> {
    let scale = minor_unit_precision(currency)?;
    let qty = Decimal::from_str(qty_decimal.trim())
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid quantity decimal"))?;
    let price = Decimal::from_str(unit_price_decimal.trim())
        .map_err(|_| ApiError::bad_request_coded("decimal_invalid", "invalid unit price decimal"))?;
    let product = qty
        .checked_mul(price)
        .ok_or_else(|| ApiError::bad_request_coded("precision_loss", "line total overflow"))?;
    let rounded = product.round_dp_with_strategy(scale, RoundingStrategy::MidpointAwayFromZero);
    Ok(format!("{rounded:.prec$}", prec = scale as usize))
}

/// Enqueues an idempotent station print dispatch into `industry_outbox` (`S05`, `D07`).
///
/// Replaying the same `(connection_key, business_key)` returns the existing outbox receipt ID
/// without creating a duplicate kitchen/station ticket.
#[allow(clippy::too_many_arguments)]
pub async fn enqueue_station_print_tx(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    command_id: Option<Uuid>,
    station_connection: &str,
    business_key: &str,
    payload: Value,
) -> Result<(Uuid, bool), ApiError> {
    if let Some(existing) = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM industry_outbox WHERE workspace_id = $1 AND project_id = $2 AND connection_key = $3 AND business_key = $4",
            vec![
                workspace_id.into(),
                project_id.into(),
                station_connection.into(),
                business_key.into(),
            ],
        ))
        .await?
    {
        return Ok((existing.try_get("", "id")?, true));
    }

    let id = Uuid::new_v4();
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO industry_outbox (
            id, workspace_id, project_id, command_id, connection_key, topic, business_key, payload, status
        )
        VALUES ($1, $2, $3, $4, $5, 'print.dispatch', $6, $7, 'pending')
        ",
        vec![
            id.into(),
            workspace_id.into(),
            project_id.into(),
            command_id.into(),
            station_connection.into(),
            business_key.into(),
            json!({"station": station_connection, "payload": payload}).into(),
        ],
    ))
    .await?;
    Ok((id, false))
}
