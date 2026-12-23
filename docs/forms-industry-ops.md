# Forms Field Contract v2 and Industry Services Operations Guide

This guide covers observability signals, alert thresholds, backup and restore checks, write-freeze procedures, outbox dead-letter replay, and compatibility rollback for Sylvode field contract v2 and industry services.

## 1. Key Operational Tables

- **Typed Projections**: `form_typed_values`, `form_typed_members`, `form_typed_geometry_bbox`, optional `form_typed_geometry` (PostGIS), `form_field_epochs`, `form_projection_jobs`.
- **Industry Core**: `industry_revisions`, `industry_bindings`, `industry_catalog_versions`, `industry_catalog_entries`, `industry_catalog_edges`, `industry_quotes`, `record_value_revisions`, `industry_resources`, `industry_reservations`, `industry_balances`, `industry_movements`, `industry_postings`.
- **Async Delivery**: `industry_commands`, `industry_outbox`, `industry_inbox`, `industry_checkpoints` (isolated from `oauth_event_outbox`).

## 2. Health Signals and Alert Thresholds

| Signal | Query / Source | Warning Threshold | Action |
|---|---|---|---|
| Projection backfill failures | `form_projection_jobs` where `status = 'failed'` | `> 0` | Inspect `error_samples`, fix source data, restart backfill; keep prior `active` epoch live. |
| Projection epoch lag | `form_field_epochs` where `status = 'building'` older than 30 min | `> 0` | Check worker throughput and DB locks; pause/resume cleanly via cursor. |
| Industry outbox DLQ depth | `industry_outbox` where `status = 'dlq'` | `> 0` | Inspect `last_error_code`, verify connector receipt before manual replay. |
| Expired worker leases | `industry_outbox` where `status = 'leased' AND lease_expires_at < now()` | `> 5` | Check worker liveness; lease recovery automatically resets stale leases every 2 seconds. |
| Double-entry posting imbalance | `SELECT posting_group FROM industry_postings GROUP BY posting_group, base_currency HAVING SUM(base_debit) <> SUM(base_credit)` | `> 0` (must always be 0) | Escalate immediately; investigate offending `source_event`. |
| Negative available stock | `SELECT id FROM industry_balances WHERE available < 0` | `> 0` (must always be 0) | Audit recent `industry_movements` and reconcile with warehouse count. |

## 3. Backup, Restore, and PostGIS Verification

1. Take logical backups with `pg_dump --format=custom` so `form_records.values`, `form_typed_*`, and `industry_*` tables are captured in a single repeatable-read snapshot.
2. Restore into a clean PostgreSQL 18 target. If `geometry` fields are in use, ensure the `postgis` extension is installed before applying migration `0191_form_typed_projections.sql`.
3. After restore, run projection verification (`POST /api/v1/forms/{form_id}/projections/backfill`) and confirm `mismatch_rows = 0` and `error_rows = 0` before activating a rebuilt epoch.

## 4. Write Freeze, Drain, and Safe Rollback

- **Freeze industry mutations**: Disable the active `industry_revisions` row (`status = 'disabled'`) for the target project. Historical records, ledgers, and safe release/cancel paths remain accessible while new mutating commands are blocked.
- **Projection epoch rollback**: Revert an active projection epoch to its recorded `source_epoch` under the project relation lock. Readers never mix epochs.
- **Compatibility rollback**: Never delete posted `industry_postings` or `industry_movements` rows to simulate a rollback. Issue a linked mirror reversal (`reversal_of`) or deploy a new signed compatibility revision with an explicit preview and approval digest.
- **Legacy v1 clients**: Clients that do not negotiate `X-SV-Field-Contract: 2` continue reading and writing legacy 32-type forms unchanged, while writes to v2-only schemas return `400 client_upgrade_required`.

## 5. Outbox Dead-Letter Replay

1. Query `industry_outbox` rows where `status = 'dlq'`.
2. For external side effects that timed out with unknown status (for example station print or payment capture), query the external connector's receipt endpoint by `business_key` first.
3. Only requeue rows confirmed as not applied externally by resetting `status = 'pending'`, `attempt = 0`, and `next_run_at = now()`.
