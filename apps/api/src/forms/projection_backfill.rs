//! Online field projection backfill (`B08`) and controlled business migrations (`B09`).
//!
//! State machine for projection epochs: `pending -> building -> verified -> active` (with
//! `failed` and `rolled_back` retaining the previous active epoch so readers never mix epochs).

use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    schema::parse_fields,
    typed_projections::{has_postgis, project_field_value},
};
use crate::error::ApiError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectionJobSummary {
    pub id: Uuid,
    pub form_id: Uuid,
    pub field_id: String,
    pub source_epoch: Option<i32>,
    pub target_epoch: i32,
    pub status: String,
    pub scanned_rows: i64,
    pub projected_rows: i64,
    pub mismatch_rows: i64,
    pub error_rows: i64,
    pub error_samples: Value,
}

/// Starts a new projection backfill job for `(form_id, field_id)` targeting `current_max_epoch + 1`.
pub async fn start_backfill_job(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    form_id: Uuid,
    field_id: &str,
    schema_version: i32,
    actor_id: Option<Uuid>,
) -> Result<ProjectionJobSummary, ApiError> {
    crate::locks::lock_relation_project(tx, project_id).await?;

    let active_row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT MAX(epoch) AS max_ep, MAX(CASE WHEN status = 'active' THEN epoch END) AS active_ep \
             FROM form_field_epochs WHERE form_id = $1 AND field_id = $2",
            vec![form_id.into(), field_id.into()],
        ))
        .await?;

    let max_ep: i32 = active_row
        .as_ref()
        .and_then(|r| r.try_get::<Option<i32>>("", "max_ep").ok().flatten())
        .unwrap_or(1);
    let source_epoch: Option<i32> = active_row
        .as_ref()
        .and_then(|r| r.try_get::<Option<i32>>("", "active_ep").ok().flatten())
        .or(Some(1));
    let target_epoch = max_ep.checked_add(1).ok_or(ApiError::Internal)?;

    let count_row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*)::bigint AS cnt FROM form_records WHERE form_id = $1",
            vec![form_id.into()],
        ))
        .await?;
    let total_rows = count_row.and_then(|r| r.try_get::<i64>("", "cnt").ok()).unwrap_or(0);

    // Ensure source epoch 1 row exists if this is the first migration for the field.
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO form_field_epochs (
            workspace_id, project_id, form_id, field_id, epoch, schema_version, status, total_rows, processed_rows, activated_at
        )
        VALUES ($1, $2, $3, $4, 1, $5, 'active', $6, $6, now())
        ON CONFLICT (form_id, field_id, epoch) DO NOTHING
        ",
        vec![
            workspace_id.into(),
            project_id.into(),
            form_id.into(),
            field_id.into(),
            schema_version.into(),
            total_rows.into(),
        ],
    ))
    .await?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO form_field_epochs (
            workspace_id, project_id, form_id, field_id, epoch, schema_version,
            source_epoch, target_epoch, status, total_rows
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $5, 'building', $8)
        ",
        vec![
            workspace_id.into(),
            project_id.into(),
            form_id.into(),
            field_id.into(),
            target_epoch.into(),
            schema_version.into(),
            source_epoch.into(),
            total_rows.into(),
        ],
    ))
    .await?;

    let job_id = Uuid::new_v4();
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO form_projection_jobs (
            id, workspace_id, project_id, form_id, field_id, schema_version,
            source_epoch, target_epoch, status, started_at, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'building', now(), $9)
        ",
        vec![
            job_id.into(),
            workspace_id.into(),
            project_id.into(),
            form_id.into(),
            field_id.into(),
            schema_version.into(),
            source_epoch.into(),
            target_epoch.into(),
            actor_id.into(),
        ],
    ))
    .await?;

    Ok(ProjectionJobSummary {
        id: job_id,
        form_id,
        field_id: field_id.to_string(),
        source_epoch,
        target_epoch,
        status: "building".to_string(),
        scanned_rows: 0,
        projected_rows: 0,
        mismatch_rows: 0,
        error_rows: 0,
        error_samples: json!([]),
    })
}

/// Runs one resumable cursor batch of a projection backfill job (`batch_size` records).
pub async fn step_backfill_job(
    tx: &DatabaseTransaction,
    job_id: Uuid,
    schema: &Value,
    batch_size: i64,
) -> Result<ProjectionJobSummary, ApiError> {
    let row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT workspace_id, project_id, form_id, field_id, source_epoch, target_epoch,
                   status, cursor_record_id, scanned_rows, projected_rows, mismatch_rows,
                   error_rows, error_samples
            FROM form_projection_jobs
            WHERE id = $1
            FOR UPDATE
            ",
            vec![job_id.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("projection job not found".to_string()))?;

    let workspace_id: Uuid = row.try_get("", "workspace_id")?;
    let project_id: Uuid = row.try_get("", "project_id")?;
    let form_id: Uuid = row.try_get("", "form_id")?;
    let field_id: String = row.try_get("", "field_id")?;
    let source_epoch: Option<i32> = row.try_get("", "source_epoch")?;
    let target_epoch: i32 = row.try_get("", "target_epoch")?;
    let status: String = row.try_get("", "status")?;
    let cursor: Option<Uuid> = row.try_get("", "cursor_record_id")?;
    let mut scanned_rows: i64 = row.try_get("", "scanned_rows")?;
    let mut projected_rows: i64 = row.try_get("", "projected_rows")?;
    let mut mismatch_rows: i64 = row.try_get("", "mismatch_rows")?;
    let mut error_rows: i64 = row.try_get("", "error_rows")?;
    let mut error_samples: Vec<Value> = row
        .try_get::<Value>("", "error_samples")?
        .as_array()
        .cloned()
        .unwrap_or_default();

    if status != "building" && status != "pending" {
        return Ok(ProjectionJobSummary {
            id: job_id,
            form_id,
            field_id,
            source_epoch,
            target_epoch,
            status,
            scanned_rows,
            projected_rows,
            mismatch_rows,
            error_rows,
            error_samples: Value::Array(error_samples),
        });
    }

    let fields = parse_fields(schema).map_err(ApiError::BadRequest)?;
    let field = fields
        .iter()
        .find(|f| f.field_id == field_id)
        .ok_or_else(|| ApiError::NotFound(format!("field `{field_id}` not found in schema")))?;
    let postgis_enabled = has_postgis(tx).await?;
    let limit = batch_size.clamp(1, 2000);

    let rec_rows = tx
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id, values
            FROM form_records
            WHERE form_id = $1
              AND ($2::uuid IS NULL OR id > $2)
            ORDER BY id ASC
            LIMIT $3
            ",
            vec![form_id.into(), cursor.into(), limit.into()],
        ))
        .await?;

    let mut next_cursor = cursor;
    let done = i64::try_from(rec_rows.len()).unwrap_or(0) < limit;

    for rec in rec_rows {
        let rec_id: Uuid = rec.try_get("", "id")?;
        let vals: Value = rec.try_get("", "values")?;
        next_cursor = Some(rec_id);
        scanned_rows += 1;

        if let Some(cell) = vals.get(&field.key)
            && !cell.is_null()
        {
            match project_field_value(
                tx,
                workspace_id,
                project_id,
                form_id,
                rec_id,
                field,
                target_epoch,
                cell,
                postgis_enabled,
            )
            .await
            {
                Ok(()) => projected_rows += 1,
                Err(err) => {
                    error_rows += 1;
                    if error_samples.len() < 20 {
                        error_samples.push(json!({
                            "record_id": rec_id,
                            "error": format!("{err:?}"),
                        }));
                    }
                }
            }
        }
    }

    // Shadow-read mismatch check when scan finishes: compare projected count vs source epoch when same schema.
    let next_status = if done {
        if let Some(src_ep) = source_epoch {
            let diff_row = tx
                .query_one(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    r"
                    SELECT COUNT(*)::bigint AS diffs
                    FROM (
                        SELECT record_id, field_type, n, n2, i, identity
                        FROM form_typed_values
                        WHERE form_id = $1 AND field_id = $2 AND epoch = $3
                        EXCEPT
                        SELECT record_id, field_type, n, n2, i, identity
                        FROM form_typed_values
                        WHERE form_id = $1 AND field_id = $2 AND epoch = $4
                    ) d
                    ",
                    vec![
                        form_id.into(),
                        field_id.clone().into(),
                        src_ep.into(),
                        target_epoch.into(),
                    ],
                ))
                .await?;
            mismatch_rows = diff_row.and_then(|r| r.try_get::<i64>("", "diffs").ok()).unwrap_or(0);
        }
        if error_rows > 0 { "failed" } else { "verified" }
    } else {
        "building"
    };

    let samples_val = Value::Array(error_samples);
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        UPDATE form_projection_jobs
        SET status = $2,
            cursor_record_id = $3,
            scanned_rows = $4,
            projected_rows = $5,
            mismatch_rows = $6,
            error_rows = $7,
            error_samples = $8,
            completed_at = CASE WHEN $2 IN ('verified', 'failed') THEN now() ELSE completed_at END,
            updated_at = now()
        WHERE id = $1
        ",
        vec![
            job_id.into(),
            next_status.into(),
            next_cursor.into(),
            scanned_rows.into(),
            projected_rows.into(),
            mismatch_rows.into(),
            error_rows.into(),
            samples_val.clone().into(),
        ],
    ))
    .await?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        UPDATE form_field_epochs
        SET status = $3,
            cursor_record_id = $4,
            processed_rows = $5,
            error_count = $6,
            error_samples = $7,
            updated_at = now()
        WHERE form_id = $1 AND field_id = $2 AND epoch = $8
        ",
        vec![
            form_id.into(),
            field_id.clone().into(),
            next_status.into(),
            next_cursor.into(),
            scanned_rows.into(),
            error_rows.into(),
            samples_val.clone().into(),
            target_epoch.into(),
        ],
    ))
    .await?;

    Ok(ProjectionJobSummary {
        id: job_id,
        form_id,
        field_id,
        source_epoch,
        target_epoch,
        status: next_status.to_string(),
        scanned_rows,
        projected_rows,
        mismatch_rows,
        error_rows,
        error_samples: samples_val,
    })
}

/// Pauses a `building` backfill job cleanly at its current cursor.
pub async fn pause_backfill_job(tx: &DatabaseTransaction, job_id: Uuid) -> Result<(), ApiError> {
    let res = tx
        .execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE form_projection_jobs SET status = 'paused', paused_at = now(), updated_at = now() \
             WHERE id = $1 AND status = 'building'",
            vec![job_id.into()],
        ))
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::conflict_coded(
            "invalid_job_state",
            "only a building projection job can be paused",
            None,
        ));
    }
    Ok(())
}

/// Resumes a `paused` backfill job from its stored cursor.
pub async fn resume_backfill_job(tx: &DatabaseTransaction, job_id: Uuid) -> Result<(), ApiError> {
    let res = tx
        .execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE form_projection_jobs SET status = 'building', paused_at = NULL, updated_at = now() \
             WHERE id = $1 AND status = 'paused'",
            vec![job_id.into()],
        ))
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::conflict_coded(
            "invalid_job_state",
            "only a paused projection job can be resumed",
            None,
        ));
    }
    Ok(())
}

/// Atomically flips a `verified` target epoch to `active` under the project relation lock.
pub async fn activate_verified_epoch(
    tx: &DatabaseTransaction,
    project_id: Uuid,
    form_id: Uuid,
    field_id: &str,
    target_epoch: i32,
) -> Result<(), ApiError> {
    crate::locks::lock_relation_project(tx, project_id).await?;

    let row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT status FROM form_field_epochs WHERE form_id = $1 AND field_id = $2 AND epoch = $3",
            vec![form_id.into(), field_id.into(), target_epoch.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("target epoch not found".to_string()))?;
    let status: String = row.try_get("", "status")?;
    if status != "verified" {
        return Err(ApiError::conflict_coded(
            "epoch_not_verified",
            "only a verified projection epoch may be activated",
            None,
        ));
    }

    // Demote previously active epoch cleanly before promoting the verified one (single-active unique index).
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE form_field_epochs SET status = 'verified', updated_at = now() \
         WHERE form_id = $1 AND field_id = $2 AND status = 'active'",
        vec![form_id.into(), field_id.into()],
    ))
    .await?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE form_field_epochs SET status = 'active', activated_at = now(), updated_at = now() \
         WHERE form_id = $1 AND field_id = $2 AND epoch = $3",
        vec![form_id.into(), field_id.into(), target_epoch.into()],
    ))
    .await?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE form_projection_jobs SET status = 'active', updated_at = now() \
         WHERE form_id = $1 AND field_id = $2 AND target_epoch = $3 AND status = 'verified'",
        vec![form_id.into(), field_id.into(), target_epoch.into()],
    ))
    .await?;
    Ok(())
}

/// Rolls back an active epoch to its `source_epoch` under the project relation lock.
pub async fn rollback_active_epoch(
    tx: &DatabaseTransaction,
    project_id: Uuid,
    form_id: Uuid,
    field_id: &str,
) -> Result<i32, ApiError> {
    crate::locks::lock_relation_project(tx, project_id).await?;

    let row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT epoch, source_epoch FROM form_field_epochs WHERE form_id = $1 AND field_id = $2 AND status = 'active'",
            vec![form_id.into(), field_id.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("no active epoch found".to_string()))?;

    let current_epoch: i32 = row.try_get("", "epoch")?;
    let source_epoch: i32 = row
        .try_get::<Option<i32>>("", "source_epoch")?
        .ok_or_else(|| ApiError::conflict_coded("no_rollback_target", "active epoch has no prior epoch", None))?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE form_field_epochs SET status = 'rolled_back', updated_at = now() \
         WHERE form_id = $1 AND field_id = $2 AND epoch = $3",
        vec![form_id.into(), field_id.into(), current_epoch.into()],
    ))
    .await?;

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE form_field_epochs SET status = 'active', activated_at = now(), updated_at = now() \
         WHERE form_id = $1 AND field_id = $2 AND epoch = $3",
        vec![form_id.into(), field_id.into(), source_epoch.into()],
    ))
    .await?;

    Ok(source_epoch)
}

/// Computes a deterministic SHA-256 preview digest for a controlled business migration (`B09`).
#[must_use]
pub fn compute_migration_preview_digest(
    form_id: Uuid,
    source_schema_version: i32,
    mapping: &Value,
    compensation_policy: &str,
) -> String {
    let canonical = serde_jcs::to_string(&json!({
        "form_id": form_id,
        "source_schema_version": source_schema_version,
        "mapping": mapping,
        "compensation_policy": compensation_policy,
    }))
    .unwrap_or_default();
    let digest = Sha256::digest(canonical.as_bytes());
    format!("sha256:{}", hex::encode(digest))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusinessMigrationRecord {
    pub id: Uuid,
    pub form_id: Uuid,
    pub source_schema_version: i32,
    pub target_schema_version: Option<i32>,
    pub preview_digest: String,
    pub compensation_policy: String,
    pub status: String,
    pub sample_report: Value,
}

/// Creates a previewed business migration (`B09`) by sampling up to 50 existing rows.
#[allow(clippy::too_many_arguments)]
pub async fn preview_business_migration(
    tx: &DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    form_id: Uuid,
    source_schema_version: i32,
    mapping: Value,
    compensation_policy: &str,
    actor_id: Option<Uuid>,
) -> Result<BusinessMigrationRecord, ApiError> {
    if !matches!(
        compensation_policy,
        "readonly_fallback" | "abort_on_error" | "quarantine"
    ) {
        return Err(ApiError::BadRequest(
            "compensation_policy must be readonly_fallback, abort_on_error, or quarantine".to_string(),
        ));
    }
    let mapping_obj = mapping
        .as_object()
        .ok_or_else(|| ApiError::BadRequest("mapping must be a JSON object".to_string()))?;
    if mapping_obj.is_empty() {
        return Err(ApiError::BadRequest(
            "mapping must contain at least one field mapping".to_string(),
        ));
    }

    let sample_rows = tx
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id, values FROM form_records WHERE form_id = $1 AND archived_at IS NULL ORDER BY id ASC LIMIT 50",
            vec![form_id.into()],
        ))
        .await?;

    let mut convertible = 0_usize;
    let mut incompatible = 0_usize;
    let mut samples = Vec::new();
    for row in &sample_rows {
        let rec_id: Uuid = row.try_get("", "id")?;
        let vals: Value = row.try_get("", "values")?;
        let mut row_ok = true;
        for (src_key, spec) in mapping_obj {
            if let Some(target_type) = spec.get("target_type").and_then(Value::as_str)
                && let Some(raw_cell) = vals.get(src_key)
                && !raw_cell.is_null()
            {
                let compatible = match target_type {
                    "quantity" | "percentage" | "multi_currency" => {
                        raw_cell.is_object() || raw_cell.is_string() || raw_cell.is_number()
                    }
                    "coded_value" | "resource" | "external_reference" => raw_cell.is_object() || raw_cell.is_string(),
                    _ => raw_cell.is_object(),
                };
                if !compatible {
                    row_ok = false;
                }
            }
        }
        if row_ok {
            convertible += 1;
        } else {
            incompatible += 1;
        }
        if samples.len() < 10 {
            samples.push(json!({ "record_id": rec_id, "convertible": row_ok }));
        }
    }

    let preview_digest =
        compute_migration_preview_digest(form_id, source_schema_version, &mapping, compensation_policy);
    let sample_report = json!({
        "sampled": sample_rows.len(),
        "convertible": convertible,
        "incompatible": incompatible,
        "readonly_fallback_needed": incompatible > 0 && compensation_policy == "readonly_fallback",
        "samples": samples,
    });
    let id = Uuid::new_v4();
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO form_business_migrations (
            id, workspace_id, project_id, form_id, source_schema_version,
            mapping, preview_digest, sample_report, compensation_policy, status, created_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'previewed', $10)
        ",
        vec![
            id.into(),
            workspace_id.into(),
            project_id.into(),
            form_id.into(),
            source_schema_version.into(),
            mapping.into(),
            preview_digest.clone().into(),
            sample_report.clone().into(),
            compensation_policy.into(),
            actor_id.into(),
        ],
    ))
    .await?;

    Ok(BusinessMigrationRecord {
        id,
        form_id,
        source_schema_version,
        target_schema_version: None,
        preview_digest,
        compensation_policy: compensation_policy.to_string(),
        status: "previewed".to_string(),
        sample_report,
    })
}

/// Records human approval for a business migration bound to `expected_digest`.
pub async fn approve_business_migration(
    tx: &DatabaseTransaction,
    migration_id: Uuid,
    form_id: Uuid,
    expected_digest: &str,
    approver_id: Uuid,
) -> Result<(), ApiError> {
    let row = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT preview_digest, status FROM form_business_migrations WHERE id = $1 AND form_id = $2 FOR UPDATE",
            vec![migration_id.into(), form_id.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("business migration not found".to_string()))?;
    let digest: String = row.try_get("", "preview_digest")?;
    let status: String = row.try_get("", "status")?;
    if status != "previewed" {
        return Err(ApiError::conflict_coded(
            "invalid_migration_state",
            "only a previewed migration may be approved",
            None,
        ));
    }
    if digest != expected_digest {
        return Err(ApiError::conflict_coded(
            "preview_stale",
            "migration preview digest does not match",
            None,
        ));
    }
    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE form_business_migrations SET status = 'approved', approved_by = $2, approved_at = now(), updated_at = now() \
         WHERE id = $1",
        vec![migration_id.into(), approver_id.into()],
    ))
    .await?;
    Ok(())
}
