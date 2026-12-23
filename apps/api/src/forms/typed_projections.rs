//! Typed field projections (`form_typed_values`, `form_typed_members`, `form_typed_geometry_bbox`,
//! and conditional `PostGIS` `form_typed_geometry`) plus tenant-scoped DB catalog snapshot loading.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rust_decimal::Decimal;
use sea_orm::{ConnectionTrait, DbBackend, Statement, Value as SeaValue};
use serde_json::Value;
use uuid::Uuid;

use super::{
    schema::{FormField, parse_fields},
    types::{
        catalog_ctx::{
            ExternalFixtureEntry, QuoteSnapshot, ScopedCatalogResolver, TreeNodeDef, TreeVersionDef, UnitSetDef,
        },
        is_v2_extended_type,
    },
};
use crate::error::ApiError;

/// Returns whether the PostgreSQL `PostGIS` extension and `form_typed_geometry` table are installed.
pub async fn has_postgis<C: ConnectionTrait>(db: &C) -> Result<bool, ApiError> {
    let row = db
        .query_one(Statement::from_string(
            DbBackend::Postgres,
            "SELECT (EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'postgis') \
             AND to_regclass('public.form_typed_geometry') IS NOT NULL) AS enabled"
                .to_string(),
        ))
        .await?;
    Ok(row.and_then(|r| r.try_get::<bool>("", "enabled").ok()).unwrap_or(false))
}

/// Loads a transaction-consistent tenant-scoped [`ScopedCatalogResolver`] from `industry_*` tables.
pub async fn load_scoped_catalog_resolver<C: ConnectionTrait>(
    db: &C,
    workspace_id: Uuid,
    project_id: Uuid,
) -> Result<ScopedCatalogResolver, ApiError> {
    let mut resolver = ScopedCatalogResolver::default();

    // 1. Catalog versions (unit_set, code_system, tree) scoped to workspace + optional project.
    let version_rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id, kind, dataset_key, version, dimension, base_unit
            FROM industry_catalog_versions
            WHERE workspace_id = $1
              AND (project_id IS NULL OR project_id = $2)
              AND status IN ('active', 'deprecated')
            ORDER BY project_id NULLS FIRST, created_at ASC
            ",
            vec![workspace_id.into(), project_id.into()],
        ))
        .await?;

    for row in version_rows {
        let cat_id: Uuid = row.try_get("", "id")?;
        let kind: String = row.try_get("", "kind")?;
        let dataset_key: String = row.try_get("", "dataset_key")?;
        let version: String = row.try_get("", "version")?;
        let dimension: Option<String> = row.try_get("", "dimension")?;
        let base_unit: Option<String> = row.try_get("", "base_unit")?;

        let entry_rows = db
            .query_all(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r"
                SELECT code, parent_code, label, active, factor_num, factor_den
                FROM industry_catalog_entries
                WHERE catalog_version_id = $1 AND workspace_id = $2
                ",
                vec![cat_id.into(), workspace_id.into()],
            ))
            .await?;

        match kind.as_str() {
            "unit_set" => {
                let mut factors = BTreeMap::new();
                for er in entry_rows {
                    let code: String = er.try_get("", "code")?;
                    let num: Option<i64> = er.try_get("", "factor_num")?;
                    let den: Option<i64> = er.try_get("", "factor_den")?;
                    if let (Some(n), Some(d)) = (num, den)
                        && d > 0
                    {
                        factors.insert(code, (i128::from(n), i128::from(d)));
                    }
                }
                let set_id = format!("{dataset_key}@{version}");
                resolver.unit_sets.insert(
                    set_id.clone(),
                    UnitSetDef {
                        id: set_id,
                        dimension: dimension.unwrap_or_default(),
                        base_unit: base_unit.unwrap_or_default(),
                        factors,
                    },
                );
            }
            "code_system" => {
                let entry_map = resolver.codes.entry((dataset_key, version)).or_default();
                for er in entry_rows {
                    let code: String = er.try_get("", "code")?;
                    let label: String = er.try_get("", "label")?;
                    let active: bool = er.try_get("", "active")?;
                    entry_map.insert(code, (label, active));
                }
            }
            "tree" => {
                let mut nodes = HashMap::new();
                for er in entry_rows {
                    let code: String = er.try_get("", "code")?;
                    let parent: Option<String> = er.try_get("", "parent_code")?;
                    let label: String = er.try_get("", "label")?;
                    nodes.insert(
                        code.clone(),
                        TreeNodeDef {
                            id: code,
                            parent,
                            label,
                        },
                    );
                }
                resolver.trees.insert(
                    (dataset_key.clone(), version.clone()),
                    TreeVersionDef {
                        tree: dataset_key,
                        version,
                        nodes,
                    },
                );
            }
            _ => {}
        }
    }

    // 2. Immutable FX quotes.
    let quote_rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
            SELECT quote_code, source, from_currency, to_currency, rate::text AS rate_text,
                   direction, to_char(effective_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS eff
            FROM industry_quotes
            WHERE workspace_id = $1
              AND (project_id IS NULL OR project_id = $2)
              AND (expires_at IS NULL OR expires_at > now())
            ORDER BY effective_at DESC
            "#,
            vec![workspace_id.into(), project_id.into()],
        ))
        .await?;
    for qr in quote_rows {
        resolver.quotes.push(QuoteSnapshot {
            id: qr.try_get("", "quote_code")?,
            source: qr.try_get("", "source")?,
            from_currency: qr.try_get("", "from_currency")?,
            to_currency: qr.try_get("", "to_currency")?,
            rate: qr.try_get("", "rate_text")?,
            direction: qr.try_get("", "direction")?,
            effective_at: qr.try_get("", "eff")?,
        });
    }

    // 3. Allocatable resources.
    let res_rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT pool, resource_id, kind, label, revision, active
            FROM industry_resources
            WHERE workspace_id = $1
              AND (project_id IS NULL OR project_id = $2)
            ",
            vec![workspace_id.into(), project_id.into()],
        ))
        .await?;
    for rr in res_rows {
        let pool: String = rr.try_get("", "pool")?;
        let rid: String = rr.try_get("", "resource_id")?;
        let kind: String = rr.try_get("", "kind")?;
        let label: String = rr.try_get("", "label")?;
        let revision: String = rr.try_get("", "revision")?;
        let active: bool = rr.try_get("", "active")?;
        resolver.resources.insert((pool, rid), (kind, label, revision, active));
    }

    // 4. External reference verified snapshots from plugin_provider_cache (real schema: query_hash, payload).
    let ext_rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
            SELECT provider_key, query_hash, payload,
                   to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS exp
            FROM plugin_provider_cache
            WHERE workspace_id = $1
              AND expires_at > now()
            "#,
            vec![workspace_id.into()],
        ))
        .await?;
    for er in ext_rows {
        let connection: String = er.try_get("", "provider_key")?;
        let query_hash: String = er.try_get("", "query_hash")?;
        let payload: Value = er.try_get("", "payload")?;
        let exp: Option<String> = er.try_get("", "exp")?;
        let pair = payload
            .get("kind")
            .and_then(Value::as_str)
            .zip(payload.get("external_id").and_then(Value::as_str))
            .or_else(|| query_hash.split_once(':'));
        if let Some((kind, ext_id)) = pair {
            let label = payload
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(ext_id)
                .to_string();
            let revision = payload.get("revision").and_then(Value::as_str).map(str::to_string);
            let verified = payload.get("verified").and_then(Value::as_bool).unwrap_or(true);
            let entry: ExternalFixtureEntry = (label, revision, verified, exp);
            resolver
                .externals
                .insert((connection, kind.to_string(), ext_id.to_string()), entry);
        }
    }

    Ok(resolver)
}

/// Active read epoch per `field_id` for a form.
///
/// Returns `Err(projection_not_ready)` if a field has recorded epochs (`pending`/`building`/`failed`)
/// and NO `active` epoch yet. Fields with zero rows in `form_field_epochs` default to epoch `1`.
pub async fn resolve_active_epoch<C: ConnectionTrait>(db: &C, form_id: Uuid, field_id: &str) -> Result<i32, ApiError> {
    let rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT epoch, status FROM form_field_epochs WHERE form_id = $1 AND field_id = $2 ORDER BY epoch DESC",
            vec![form_id.into(), field_id.into()],
        ))
        .await?;
    if rows.is_empty() {
        return Ok(1);
    }
    for row in &rows {
        let status: String = row.try_get("", "status")?;
        if status == "active" {
            return Ok(row.try_get("", "epoch")?);
        }
    }
    Err(ApiError::Coded {
        status: 409,
        code: "projection_not_ready",
        message: format!("typed projection for field `{field_id}` is not active yet"),
        details: Some(serde_json::json!({
            "field_id": field_id,
            "retryable": true,
        })),
    })
}

/// All epochs that must be written atomically during a record mutation (`active` + any `building`/`verified` target).
pub async fn writable_epochs_for_form<C: ConnectionTrait>(
    db: &C,
    form_id: Uuid,
) -> Result<HashMap<String, Vec<i32>>, ApiError> {
    let rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT field_id, epoch
            FROM form_field_epochs
            WHERE form_id = $1
              AND status IN ('active', 'building', 'verified')
            ORDER BY field_id, epoch
            ",
            vec![form_id.into()],
        ))
        .await?;
    let mut map: HashMap<String, Vec<i32>> = HashMap::new();
    for row in rows {
        let field_id: String = row.try_get("", "field_id")?;
        let epoch: i32 = row.try_get("", "epoch")?;
        let list = map.entry(field_id).or_default();
        if !list.contains(&epoch) {
            list.push(epoch);
        }
    }
    Ok(map)
}

/// Atomically refreshes typed projection rows for a single record across all writable epochs.
pub async fn refresh_typed_projections<C: ConnectionTrait>(
    db: &C,
    workspace_id: Uuid,
    project_id: Uuid,
    form_id: Uuid,
    record_id: Uuid,
    schema: &Value,
    values: &Value,
) -> Result<(), ApiError> {
    let fields = parse_fields(schema).map_err(ApiError::BadRequest)?;
    let has_any_v2 = fields.iter().any(|f| is_v2_extended_type(&f.field_type));
    if !has_any_v2 {
        return Ok(());
    }

    let postgis_enabled = has_postgis(db).await?;
    let epochs_by_field = writable_epochs_for_form(db, form_id).await?;

    // Clear all previous typed projections for this record so null/cleared fields leave zero stale rows.
    db.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM form_typed_values WHERE record_id = $1",
        vec![record_id.into()],
    ))
    .await?;
    db.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM form_typed_members WHERE record_id = $1",
        vec![record_id.into()],
    ))
    .await?;
    db.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM form_typed_geometry_bbox WHERE record_id = $1",
        vec![record_id.into()],
    ))
    .await?;
    if postgis_enabled {
        db.execute(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM form_typed_geometry WHERE record_id = $1",
            vec![record_id.into()],
        ))
        .await?;
    }

    for field in &fields {
        if !is_v2_extended_type(&field.field_type) {
            continue;
        }
        let Some(val) = values.get(&field.key) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        let epochs = epochs_by_field
            .get(&field.field_id)
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| vec![1]);
        for epoch in epochs {
            project_field_value(
                db,
                workspace_id,
                project_id,
                form_id,
                record_id,
                field,
                epoch,
                val,
                postgis_enabled,
            )
            .await?;
        }
    }

    Ok(())
}

/// Projects a single field value into a specific `epoch` (used by both live writes and backfill jobs).
#[allow(clippy::too_many_arguments)]
pub async fn project_field_value<C: ConnectionTrait>(
    db: &C,
    workspace_id: Uuid,
    project_id: Uuid,
    form_id: Uuid,
    record_id: Uuid,
    field: &FormField,
    epoch: i32,
    val: &Value,
    postgis_enabled: bool,
) -> Result<(), ApiError> {
    if val.is_null() {
        return Ok(());
    }
    let Some(obj) = val.as_object() else {
        return Ok(());
    };
    let value_version = obj
        .get("v")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(1);

    match field.field_type.as_str() {
        "quantity" => {
            let n = obj.get("base_decimal").and_then(Value::as_str);
            let n2 = obj.get("decimal").and_then(Value::as_str);
            let unit = obj.get("unit").and_then(Value::as_str);
            let dimension = field.quantity.as_ref().map(|c| c.dimension.as_str());
            let source_rev = obj.get("unit_set").and_then(Value::as_str);
            insert_typed_row(
                db,
                TypedRowInsert {
                    workspace_id,
                    project_id,
                    form_id,
                    record_id,
                    field_id: &field.field_id,
                    epoch,
                    field_type: "quantity",
                    value_version,
                    source_revision: source_rev,
                    n,
                    n2,
                    i: None,
                    unit,
                    dimension,
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "quantity",
                    )
                },
            )
            .await?;
        }
        "date_range" => {
            let start_date = obj.get("start").and_then(Value::as_str);
            let end_date = obj.get("end").and_then(Value::as_str);
            let days = obj.get("days").and_then(Value::as_i64);
            let date_span = match (start_date, end_date) {
                (Some(s), Some(e)) => Some(format!("[{s},{e})")),
                _ => None,
            };
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    i: days,
                    start_date,
                    end_date,
                    date_span: date_span.as_deref(),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "date_range",
                    )
                },
            )
            .await?;
        }
        "datetime_range" => {
            let start_ts = obj.get("start_utc").and_then(Value::as_str);
            let end_ts = obj.get("end_utc").and_then(Value::as_str);
            let elapsed_ms = obj
                .get("elapsed_ms")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| obj.get("elapsed_ms").and_then(Value::as_i64));
            let source_rev = obj.get("tzdb_version").and_then(Value::as_str);
            let ts_span = match (start_ts, end_ts) {
                (Some(s), Some(e)) => Some(format!("[{s},{e})")),
                _ => None,
            };
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    source_revision: source_rev,
                    i: elapsed_ms,
                    start_ts,
                    end_ts,
                    ts_span: ts_span.as_deref(),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "datetime_range",
                    )
                },
            )
            .await?;
        }
        "duration" => {
            let ms = obj
                .get("ms")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| obj.get("ms").and_then(Value::as_i64));
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    i: ms,
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "duration",
                    )
                },
            )
            .await?;
        }
        "coded_value" => {
            let system = obj.get("system").and_then(Value::as_str).unwrap_or("");
            let version = obj.get("version").and_then(Value::as_str).unwrap_or("");
            let code = obj.get("code").and_then(Value::as_str).unwrap_or("");
            let identity = format!("{system}|{version}|{code}");
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    source_revision: Some(version),
                    identity: Some(&identity),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "coded_value",
                    )
                },
            )
            .await?;
        }
        "numeric_range" => {
            let min_b = obj
                .get("min_base_decimal")
                .and_then(Value::as_str)
                .or_else(|| obj.get("min_decimal").and_then(Value::as_str));
            let max_b = obj
                .get("max_base_decimal")
                .and_then(Value::as_str)
                .or_else(|| obj.get("max_decimal").and_then(Value::as_str));
            let bounds = obj.get("bounds").and_then(Value::as_str).unwrap_or("[]");
            let lb = bounds.chars().next().unwrap_or('[');
            let ub = bounds.chars().nth(1).unwrap_or(']');
            let lo = min_b.unwrap_or("");
            let hi = max_b.unwrap_or("");
            let num_span = format!("{lb}{lo},{hi}{ub}");
            let unit = obj.get("unit").and_then(Value::as_str);
            let dimension = field.numeric_range.as_ref().map(|c| c.dimension.as_str());
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    n: min_b,
                    n2: max_b,
                    unit,
                    dimension,
                    num_span: Some(&num_span),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "numeric_range",
                    )
                },
            )
            .await?;
        }
        "percentage" => {
            let ratio = obj.get("ratio").and_then(Value::as_str);
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    n: ratio,
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "percentage",
                    )
                },
            )
            .await?;
        }
        "multi_currency" => {
            let orig_dec = obj.get("decimal").and_then(Value::as_str);
            let base_dec = obj.get("base_decimal").and_then(Value::as_str);
            let currency = obj.get("currency").and_then(Value::as_str);
            let base_currency = obj.get("base_currency").and_then(Value::as_str);
            let quote_id = obj.get("quote_id").and_then(Value::as_str);
            let posted_at = obj.get("posted_at").and_then(Value::as_str);
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    source_revision: quote_id,
                    n: orig_dec,
                    n2: base_dec,
                    currency,
                    base_currency,
                    start_ts: posted_at,
                    snapshot_ref: quote_id,
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "multi_currency",
                    )
                },
            )
            .await?;
        }
        "tree_select" => {
            let tree = obj.get("tree").and_then(Value::as_str).unwrap_or("");
            let version = obj.get("version").and_then(Value::as_str).unwrap_or("");
            let paths = obj.get("paths").and_then(Value::as_array);
            let single_sort_key = paths
                .filter(|arr| arr.len() == 1)
                .and_then(|arr| arr.first())
                .and_then(Value::as_array)
                .map(|p| p.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("/"));
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    source_revision: Some(version),
                    identity: single_sort_key.as_deref(),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "tree_select",
                    )
                },
            )
            .await?;

            // Insert closure rows: one per (node_id, ancestor_id, depth) where depth=0 is self.
            let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();
            if let Some(paths_arr) = paths {
                for path_val in paths_arr {
                    let Some(nodes) = path_val.as_array() else { continue };
                    let strs: Vec<&str> = nodes.iter().filter_map(Value::as_str).collect();
                    let Some(&leaf) = strs.last() else { continue };
                    for (idx, &ancestor) in strs.iter().enumerate() {
                        let depth = i32::try_from(strs.len().saturating_sub(1).saturating_sub(idx)).unwrap_or(0);
                        if seen_pairs.insert((leaf.to_string(), ancestor.to_string())) {
                            db.execute(Statement::from_sql_and_values(
                                DbBackend::Postgres,
                                r"
                                INSERT INTO form_typed_members (
                                    workspace_id, project_id, form_id, record_id, field_id, epoch,
                                    tree_key, tree_version, node_id, ancestor_id, depth
                                )
                                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                                ON CONFLICT DO NOTHING
                                ",
                                vec![
                                    workspace_id.into(),
                                    project_id.into(),
                                    form_id.into(),
                                    record_id.into(),
                                    field.field_id.clone().into(),
                                    epoch.into(),
                                    tree.into(),
                                    version.into(),
                                    leaf.into(),
                                    ancestor.into(),
                                    depth.into(),
                                ],
                            ))
                            .await?;
                        }
                    }
                }
            }
        }
        "resource" => {
            let pool = obj.get("pool").and_then(Value::as_str).unwrap_or("");
            let rid = obj.get("resource_id").and_then(Value::as_str).unwrap_or("");
            let rev = obj.get("revision").and_then(Value::as_str);
            let identity = format!("{pool}|{rid}");
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    source_revision: rev,
                    identity: Some(&identity),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "resource",
                    )
                },
            )
            .await?;
        }
        "external_reference" => {
            let conn = obj.get("connection").and_then(Value::as_str).unwrap_or("");
            let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("");
            let ext_id = obj.get("external_id").and_then(Value::as_str).unwrap_or("");
            let rev = obj.get("revision").and_then(Value::as_str);
            let identity = format!("{conn}|{kind}|{ext_id}");
            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    source_revision: rev,
                    identity: Some(&identity),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "external_reference",
                    )
                },
            )
            .await?;
        }
        "geometry" => {
            if !postgis_enabled {
                return Err(ApiError::Coded {
                    status: 503,
                    code: "capability_unavailable",
                    message: "spatial engine (PostGIS) is required to store geometry fields".to_string(),
                    details: Some(serde_json::json!({
                        "capability": "postgis",
                        "field_id": field.field_id,
                    })),
                });
            }
            let geojson = obj
                .get("geojson")
                .ok_or_else(|| ApiError::BadRequest("missing geojson".into()))?;
            let shape = geojson.get("type").and_then(Value::as_str).unwrap_or("Point");
            let bbox = obj
                .get("bbox")
                .and_then(Value::as_array)
                .filter(|b| b.len() == 4)
                .ok_or_else(|| ApiError::BadRequest("missing geometry bbox".into()))?;
            let min_lon = bbox.first().and_then(Value::as_f64).unwrap_or(0.0);
            let min_lat = bbox.get(1).and_then(Value::as_f64).unwrap_or(0.0);
            let max_lon = bbox.get(2).and_then(Value::as_f64).unwrap_or(0.0);
            let max_lat = bbox.get(3).and_then(Value::as_f64).unwrap_or(0.0);
            let geojson_str = serde_json::to_string(geojson).map_err(|_| ApiError::Internal)?;

            insert_typed_row(
                db,
                TypedRowInsert {
                    value_version,
                    identity: Some(shape),
                    ..TypedRowInsert::empty(
                        workspace_id,
                        project_id,
                        form_id,
                        record_id,
                        &field.field_id,
                        epoch,
                        "geometry",
                    )
                },
            )
            .await?;

            db.execute(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r"
                INSERT INTO form_typed_geometry_bbox (
                    workspace_id, project_id, form_id, record_id, field_id, epoch,
                    shape, min_lon, min_lat, max_lon, max_lat, geojson
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                ON CONFLICT (record_id, field_id, epoch) DO UPDATE SET
                    shape = EXCLUDED.shape,
                    min_lon = EXCLUDED.min_lon,
                    min_lat = EXCLUDED.min_lat,
                    max_lon = EXCLUDED.max_lon,
                    max_lat = EXCLUDED.max_lat,
                    geojson = EXCLUDED.geojson,
                    updated_at = now()
                ",
                vec![
                    workspace_id.into(),
                    project_id.into(),
                    form_id.into(),
                    record_id.into(),
                    field.field_id.clone().into(),
                    epoch.into(),
                    shape.into(),
                    min_lon.into(),
                    min_lat.into(),
                    max_lon.into(),
                    max_lat.into(),
                    geojson.clone().into(),
                ],
            ))
            .await?;

            db.execute(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r"
                INSERT INTO form_typed_geometry (
                    workspace_id, project_id, form_id, record_id, field_id, epoch, geom, bbox
                )
                VALUES (
                    $1, $2, $3, $4, $5, $6,
                    ST_SetSRID(ST_GeomFromGeoJSON($7), 4326),
                    Box2D(ST_SetSRID(ST_GeomFromGeoJSON($7), 4326))
                )
                ON CONFLICT (record_id, field_id, epoch) DO UPDATE SET
                    geom = EXCLUDED.geom,
                    bbox = EXCLUDED.bbox,
                    updated_at = now()
                ",
                vec![
                    workspace_id.into(),
                    project_id.into(),
                    form_id.into(),
                    record_id.into(),
                    field.field_id.clone().into(),
                    epoch.into(),
                    geojson_str.into(),
                ],
            ))
            .await?;
        }
        _ => {}
    }

    Ok(())
}

/// Counts projected rows for a field in `form_typed_values` (used by `schema_insights`).
pub async fn count_typed_projected_rows<C: ConnectionTrait>(
    db: &C,
    form_id: Uuid,
    field_id: &str,
) -> Result<i64, ApiError> {
    let epoch = resolve_active_epoch(db, form_id, field_id).await.unwrap_or(1);
    let row = db
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT COUNT(*)::bigint AS cnt
            FROM form_typed_values v
            JOIN form_records r ON r.id = v.record_id
            WHERE v.form_id = $1 AND v.field_id = $2 AND v.epoch = $3 AND r.archived_at IS NULL
            ",
            vec![form_id.into(), field_id.into(), epoch.into()],
        ))
        .await?;
    Ok(row.and_then(|r| r.try_get::<i64>("", "cnt").ok()).unwrap_or(0))
}

struct TypedRowInsert<'a> {
    workspace_id: Uuid,
    project_id: Uuid,
    form_id: Uuid,
    record_id: Uuid,
    field_id: &'a str,
    epoch: i32,
    field_type: &'a str,
    value_version: i32,
    source_revision: Option<&'a str>,
    n: Option<&'a str>,
    n2: Option<&'a str>,
    i: Option<i64>,
    unit: Option<&'a str>,
    dimension: Option<&'a str>,
    currency: Option<&'a str>,
    base_currency: Option<&'a str>,
    start_date: Option<&'a str>,
    end_date: Option<&'a str>,
    start_ts: Option<&'a str>,
    end_ts: Option<&'a str>,
    date_span: Option<&'a str>,
    ts_span: Option<&'a str>,
    num_span: Option<&'a str>,
    identity: Option<&'a str>,
    snapshot_ref: Option<&'a str>,
}

impl<'a> TypedRowInsert<'a> {
    const fn empty(
        workspace_id: Uuid,
        project_id: Uuid,
        form_id: Uuid,
        record_id: Uuid,
        field_id: &'a str,
        epoch: i32,
        field_type: &'a str,
    ) -> Self {
        Self {
            workspace_id,
            project_id,
            form_id,
            record_id,
            field_id,
            epoch,
            field_type,
            value_version: 1,
            source_revision: None,
            n: None,
            n2: None,
            i: None,
            unit: None,
            dimension: None,
            currency: None,
            base_currency: None,
            start_date: None,
            end_date: None,
            start_ts: None,
            end_ts: None,
            date_span: None,
            ts_span: None,
            num_span: None,
            identity: None,
            snapshot_ref: None,
        }
    }
}

fn opt_str_param(val: Option<&str>) -> SeaValue {
    val.map_or_else(|| SeaValue::from(None::<String>), |s| SeaValue::from(s.to_string()))
}

async fn insert_typed_row<C: ConnectionTrait>(db: &C, row: TypedRowInsert<'_>) -> Result<(), ApiError> {
    // Validate numeric strings before casting in SQL so malformed payloads never trigger opaque PG cast errors.
    if let Some(n) = row.n {
        n.parse::<Decimal>()
            .map_err(|_| ApiError::BadRequest("invalid numeric projection".into()))?;
    }
    if let Some(n2) = row.n2 {
        n2.parse::<Decimal>()
            .map_err(|_| ApiError::BadRequest("invalid numeric projection".into()))?;
    }

    db.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO form_typed_values (
            workspace_id, project_id, form_id, record_id, field_id, epoch,
            field_type, value_version, source_revision,
            n, n2, i, unit, dimension, currency, base_currency,
            start_date, end_date, start_ts, end_ts,
            date_span, ts_span, num_span, identity, snapshot_ref
        )
        VALUES (
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9,
            $10::numeric, $11::numeric, $12, $13, $14, $15, $16,
            $17::date, $18::date, $19::timestamptz, $20::timestamptz,
            $21::daterange, $22::tstzrange, $23::numrange, $24, $25
        )
        ON CONFLICT (record_id, field_id, epoch) DO UPDATE SET
            field_type = EXCLUDED.field_type,
            value_version = EXCLUDED.value_version,
            source_revision = EXCLUDED.source_revision,
            n = EXCLUDED.n,
            n2 = EXCLUDED.n2,
            i = EXCLUDED.i,
            unit = EXCLUDED.unit,
            dimension = EXCLUDED.dimension,
            currency = EXCLUDED.currency,
            base_currency = EXCLUDED.base_currency,
            start_date = EXCLUDED.start_date,
            end_date = EXCLUDED.end_date,
            start_ts = EXCLUDED.start_ts,
            end_ts = EXCLUDED.end_ts,
            date_span = EXCLUDED.date_span,
            ts_span = EXCLUDED.ts_span,
            num_span = EXCLUDED.num_span,
            identity = EXCLUDED.identity,
            snapshot_ref = EXCLUDED.snapshot_ref,
            updated_at = now()
        ",
        vec![
            row.workspace_id.into(),
            row.project_id.into(),
            row.form_id.into(),
            row.record_id.into(),
            row.field_id.into(),
            row.epoch.into(),
            row.field_type.into(),
            row.value_version.into(),
            opt_str_param(row.source_revision),
            opt_str_param(row.n),
            opt_str_param(row.n2),
            row.i.into(),
            opt_str_param(row.unit),
            opt_str_param(row.dimension),
            opt_str_param(row.currency),
            opt_str_param(row.base_currency),
            opt_str_param(row.start_date),
            opt_str_param(row.end_date),
            opt_str_param(row.start_ts),
            opt_str_param(row.end_ts),
            opt_str_param(row.date_span),
            opt_str_param(row.ts_span),
            opt_str_param(row.num_span),
            opt_str_param(row.identity),
            opt_str_param(row.snapshot_ref),
        ],
    ))
    .await?;
    Ok(())
}
