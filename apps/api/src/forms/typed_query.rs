//! Typed record query, sort, group, and exact metric aggregation engine (`B06`, `B07`).
//!
//! Backs `POST /api/v1/forms/{form_id}/records/query` and shares its SQL planner with saved views,
//! pivot/group summaries, and aggregates. All filtering, sorting, and metrics run against
//! `form_typed_values`, `form_typed_members`, `form_typed_geometry_bbox`, and (when installed)
//! `PostGIS` `form_typed_geometry` with bound parameters only and zero floating-point math.

use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;

use rust_decimal::Decimal;
use sea_orm::{ConnectionTrait, DbBackend, Statement, Value as SeaValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    read_policy::QueryReadGuard,
    schema::{FormField, parse_fields},
    typed_projections::{has_postgis, resolve_active_epoch},
    types::{
        catalog_ctx::{FieldDependencyResolver, ScopedCatalogResolver},
        field_type, is_v2_extended_type,
        measurement::{convert_exact_to_scale, parse_strict_decimal_value},
        v2_metadata::{V2TypeMeta, v2_meta},
    },
};
use crate::error::ApiError;

const MAX_FILTER_LEAVES: usize = 20;
const MAX_FILTER_DEPTH: usize = 8;
const DEFAULT_PER_PAGE: u32 = 50;
const MAX_PER_PAGE: u32 = 200;

#[derive(Debug, Clone, Deserialize)]
pub struct TypedQueryRequest {
    #[serde(default = "default_contract")]
    pub contract: u32,
    #[serde(default)]
    pub view_id: Option<Uuid>,
    /// `None` = inherit view filter; `Some(Value::Null)` = explicitly clear view filter.
    #[serde(default)]
    pub filter: Option<Value>,
    /// `None` = unrestricted; `Some([])` = explicit empty set (zero rows).
    #[serde(default)]
    pub record_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    pub sort: Vec<TypedSortSpec>,
    #[serde(default)]
    pub group_by: Vec<TypedGroupSpec>,
    #[serde(default)]
    pub metrics: Vec<TypedMetricSpec>,
    #[serde(default = "default_page")]
    pub page: u32,
    #[serde(default = "default_per_page")]
    pub per_page: u32,
    #[serde(default)]
    pub include_archived: bool,
}

const fn default_contract() -> u32 {
    2
}
const fn default_page() -> u32 {
    1
}
const fn default_per_page() -> u32 {
    DEFAULT_PER_PAGE
}

#[derive(Debug, Clone, Deserialize)]
pub struct TypedSortSpec {
    #[serde(default)]
    pub field_id: Option<String>,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default = "default_asc")]
    pub dir: String,
}

fn default_asc() -> String {
    "asc".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct TypedGroupSpec {
    #[serde(default)]
    pub field_id: Option<String>,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TypedMetricSpec {
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub field_id: Option<String>,
    #[serde(default)]
    pub field: Option<String>,
    pub op: String,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub weight_field_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypedMetricResult {
    pub field_id: String,
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub value: Option<String>,
    pub count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partitions: Option<Vec<TypedMetricPartition>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypedMetricPartition {
    pub key: String,
    pub value: Option<String>,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypedGroupBucket {
    pub group: BTreeMap<String, Option<String>>,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypedQueryRow {
    pub id: Uuid,
    pub title: String,
    pub values: Value,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypedQueryResponse {
    pub items: Vec<TypedQueryRow>,
    pub page: u32,
    pub per_page: u32,
    pub total: i64,
    pub total_pages: u64,
    pub metrics: Vec<TypedMetricResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<TypedGroupBucket>,
}

fn op_denied(field_id: &str, detail: impl Into<String>) -> ApiError {
    ApiError::Coded {
        status: 400,
        code: "field_operation_denied",
        message: detail.into(),
        details: Some(json!({ "field_id": field_id })),
    }
}

fn bad_query(detail: impl Into<String>) -> ApiError {
    ApiError::BadRequest(detail.into())
}

fn meta_for_field(field: &FormField) -> Result<V2TypeMeta, ApiError> {
    let ty =
        field_type(&field.field_type).ok_or_else(|| bad_query(format!("unknown field type `{}`", field.field_type)))?;
    Ok(v2_meta(ty.name()))
}

fn find_field<'a>(
    fields: &'a [FormField],
    field_id: Option<&str>,
    field_key: Option<&str>,
) -> Result<&'a FormField, ApiError> {
    if let Some(fid) = field_id {
        return fields
            .iter()
            .find(|f| f.field_id == fid)
            .ok_or_else(|| bad_query(format!("unknown field_id `{fid}`")));
    }
    if let Some(key) = field_key {
        return fields
            .iter()
            .find(|f| f.key == key)
            .ok_or_else(|| bad_query(format!("unknown field `{key}`")));
    }
    Err(bad_query("field_id or field is required"))
}

struct QueryBuildCtx<'a> {
    fields: &'a [FormField],
    guard: &'a QueryReadGuard<'a>,
    resolver: &'a ScopedCatalogResolver,
    epochs: &'a HashMap<String, i32>,
    postgis: bool,
    params: Vec<SeaValue>,
    alias_seq: usize,
    leaves: usize,
}

impl QueryBuildCtx<'_> {
    fn push_param(&mut self, v: SeaValue) -> usize {
        self.params.push(v);
        self.params.len()
    }

    fn next_alias(&mut self, prefix: &str) -> String {
        self.alias_seq += 1;
        format!("{prefix}_{}", self.alias_seq)
    }

    fn epoch_of(&self, field_id: &str) -> i32 {
        self.epochs.get(field_id).copied().unwrap_or(1)
    }

    fn check_readable(&self, field: &FormField) -> Result<(), ApiError> {
        if !self.guard.can_query_field(&field.key) {
            return Err(op_denied(
                &field.field_id,
                format!("querying field `{}` is denied by read or mask policy", field.key),
            ));
        }
        Ok(())
    }
}

/// Executes a typed record query against `form_records` joined with typed projection tables.
#[allow(clippy::too_many_arguments)]
pub async fn execute_typed_query<C: ConnectionTrait>(
    db: &C,
    project_id: Uuid,
    form_id: Uuid,
    schema: &Value,
    guard: &QueryReadGuard<'_>,
    resolver: &ScopedCatalogResolver,
    scope_predicate_sql: Option<&str>,
    scope_params: Vec<SeaValue>,
    req: &TypedQueryRequest,
) -> Result<TypedQueryResponse, ApiError> {
    if req.contract != 2 {
        return Err(bad_query("POST records/query requires contract=2"));
    }
    let page = req.page.max(1);
    let per_page = req.per_page.clamp(1, MAX_PER_PAGE);
    let fields = parse_fields(schema).map_err(ApiError::BadRequest)?;

    // Resolve active epochs for every v2 extended field in the schema (fails closed with
    // `projection_not_ready` if a referenced v2 field is currently unready).
    let mut epochs = HashMap::new();
    for f in &fields {
        if is_v2_extended_type(&f.field_type) {
            let ep = resolve_active_epoch(db, form_id, &f.field_id).await?;
            epochs.insert(f.field_id.clone(), ep);
        }
    }

    // Explicit empty `record_ids: []` yields zero rows immediately after permission/epoch checks.
    if req.record_ids.as_ref().is_some_and(Vec::is_empty) {
        let empty_metrics = build_empty_metrics(&fields, &req.metrics)?;
        return Ok(TypedQueryResponse {
            items: Vec::new(),
            page,
            per_page,
            total: 0,
            total_pages: 0,
            metrics: empty_metrics,
            groups: Vec::new(),
        });
    }

    let postgis = has_postgis(db).await?;
    let mut ctx = QueryBuildCtx {
        fields: &fields,
        guard,
        resolver,
        epochs: &epochs,
        postgis,
        params: Vec::new(),
        alias_seq: 0,
        leaves: 0,
    };

    let mut clauses: Vec<String> = Vec::new();
    let p_form = ctx.push_param(form_id.into());
    let p_proj = ctx.push_param(project_id.into());
    clauses.push(format!("r.form_id = ${p_form} AND r.project_id = ${p_proj}"));
    if !req.include_archived {
        clauses.push("r.archived_at IS NULL".to_string());
    }
    if let Some(ids) = &req.record_ids {
        let p_ids = ctx.push_param(ids.clone().into());
        clauses.push(format!("r.id = ANY(${p_ids})"));
    }
    if let Some(scope_sql) = scope_predicate_sql
        && !scope_sql.trim().is_empty()
    {
        // Re-index $1..$n in scope_sql to current parameter offset.
        let base_idx = ctx.params.len();
        let mut reindexed = scope_sql.to_string();
        for idx in (1..=scope_params.len()).rev() {
            let from = format!("${idx}");
            let to = format!("${}", base_idx + idx);
            reindexed = reindexed.replace(&from, &to);
        }
        ctx.params.extend(scope_params);
        clauses.push(format!("({reindexed})"));
    }

    if let Some(filter_val) = &req.filter
        && !filter_val.is_null()
    {
        let pred = build_filter_sql(&mut ctx, filter_val, 0)?;
        clauses.push(pred);
    }

    let where_sql = clauses.join(" AND ");

    // Build sort JOINs and ORDER BY clause.
    let mut sort_joins = Vec::new();
    let mut order_terms = Vec::new();
    for spec in &req.sort {
        let field = find_field(&fields, spec.field_id.as_deref(), spec.field.as_deref())?;
        ctx.check_readable(field)?;
        let dir = match spec.dir.to_ascii_lowercase().as_str() {
            "asc" => "ASC",
            "desc" => "DESC",
            other => return Err(bad_query(format!("invalid sort dir `{other}`"))),
        };
        let meta = meta_for_field(field)?;
        if meta.sort_keys.is_empty() {
            return Err(op_denied(
                &field.field_id,
                format!("field type `{}` does not support sorting", field.field_type),
            ));
        }
        if field.field_type == "tree_select" && field.tree_select.as_ref().is_some_and(|c| c.multiple) {
            return Err(op_denied(
                &field.field_id,
                "sorting multi-select tree_select fields is forbidden",
            ));
        }
        let sort_by = spec
            .by
            .as_deref()
            .unwrap_or_else(|| meta.sort_keys.first().copied().unwrap_or("value"));
        if !meta.sort_keys.contains(&sort_by) {
            return Err(op_denied(
                &field.field_id,
                format!("sort key `{sort_by}` is not declared for `{}`", field.field_type),
            ));
        }
        let alias = ctx.next_alias("srt");
        if is_v2_extended_type(&field.field_type) {
            let ep = ctx.epoch_of(&field.field_id);
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            sort_joins.push(format!(
                "LEFT JOIN form_typed_values {alias} ON {alias}.record_id = r.id \
                 AND {alias}.form_id = r.form_id AND {alias}.field_id = ${p_fid} AND {alias}.epoch = ${p_ep}"
            ));
            let col = sort_column_for_v2(&field.field_type, sort_by)
                .ok_or_else(|| op_denied(&field.field_id, "unsupported sort column"))?;
            order_terms.push(format!("{alias}.{col} {dir} NULLS LAST"));
        } else {
            let p_key = ctx.push_param(field.key.clone().into());
            sort_joins.push(format!(
                "LEFT JOIN form_record_field_index {alias} ON {alias}.record_id = r.id \
                 AND {alias}.form_id = r.form_id AND {alias}.field_key = ${p_key}"
            ));
            let col = match field.field_type.as_str() {
                "integer" | "number" | "amount" => "value_decimal",
                "date" | "datetime" => "value_datetime",
                "boolean" => "value_bool",
                _ => "value_text",
            };
            order_terms.push(format!("{alias}.{col} {dir} NULLS LAST"));
        }
    }
    order_terms.push("r.id ASC".to_string());
    let join_sql = sort_joins.join(" ");
    let order_sql = order_terms.join(", ");

    // 1. Total count over full filtered set.
    let count_sql = format!("SELECT COUNT(*)::bigint AS total FROM form_records r WHERE {where_sql}");
    let total_row = db
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            count_sql,
            ctx.params.clone(),
        ))
        .await?;
    let total: i64 = total_row.and_then(|r| r.try_get::<i64>("", "total").ok()).unwrap_or(0);
    let total_pages = if total <= 0 {
        0
    } else {
        let t = u64::try_from(total).unwrap_or(0);
        let pp = u64::from(per_page);
        t.div_ceil(pp)
    };

    // 2. Paginated items.
    let offset = i64::from(page.saturating_sub(1)) * i64::from(per_page);
    let mut item_params = ctx.params.clone();
    let p_limit = item_params.len() + 1;
    item_params.push(i64::from(per_page).into());
    let p_offset = item_params.len() + 1;
    item_params.push(offset.into());

    let items_sql = format!(
        "SELECT r.id, r.title, r.values, \
         to_char(r.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at, \
         to_char(r.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at, \
         to_char(r.archived_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS archived_at \
         FROM form_records r {join_sql} WHERE {where_sql} ORDER BY {order_sql} LIMIT ${p_limit} OFFSET ${p_offset}"
    );
    let rows = db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            items_sql,
            item_params,
        ))
        .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(TypedQueryRow {
            id: row.try_get("", "id")?,
            title: row.try_get("", "title")?,
            values: row.try_get("", "values")?,
            created_at: row.try_get("", "created_at")?,
            updated_at: row.try_get("", "updated_at")?,
            archived_at: row.try_get("", "archived_at")?,
        });
    }

    // 3. Exact server-side metrics over the FULL filtered set.
    let mut metrics_out = Vec::with_capacity(req.metrics.len());
    for m in &req.metrics {
        let field = find_field(&fields, m.field_id.as_deref(), m.field.as_deref())?;
        ctx.check_readable(field)?;
        let res = compute_metric(db, &ctx, &where_sql, field, m).await?;
        metrics_out.push(res);
    }

    // 4. Optional group_by buckets (single or multi-field grouping on typed projections).
    let groups = if req.group_by.is_empty() {
        Vec::new()
    } else {
        compute_groups(db, &ctx, &where_sql, &req.group_by).await?
    };

    Ok(TypedQueryResponse {
        items,
        page,
        per_page,
        total,
        total_pages,
        metrics: metrics_out,
        groups,
    })
}

fn build_empty_metrics(fields: &[FormField], specs: &[TypedMetricSpec]) -> Result<Vec<TypedMetricResult>, ApiError> {
    let mut out = Vec::with_capacity(specs.len());
    for m in specs {
        let field = find_field(fields, m.field_id.as_deref(), m.field.as_deref())?;
        out.push(TypedMetricResult {
            field_id: field.field_id.clone(),
            op: m.op.clone(),
            alias: m.alias.clone(),
            by: m.by.clone(),
            unit: m.unit.clone(),
            currency: m.currency.clone(),
            value: None,
            count: 0,
            partitions: None,
        });
    }
    Ok(out)
}

fn sort_column_for_v2(field_type: &str, by: &str) -> Option<&'static str> {
    match (field_type, by) {
        ("quantity", "base_decimal")
        | ("numeric_range", "min")
        | ("percentage", "ratio")
        | ("multi_currency", "decimal") => Some("n"),
        ("numeric_range", "max") | ("multi_currency", "base_decimal") => Some("n2"),
        ("date_range", "start") => Some("start_date"),
        ("date_range", "end") => Some("end_date"),
        ("date_range", "days") | ("datetime_range", "elapsed_ms") | ("duration", "ms") => Some("i"),
        ("datetime_range", "start_utc") => Some("start_ts"),
        ("datetime_range", "end_utc") => Some("end_ts"),
        ("coded_value", "code" | "identity")
        | ("tree_select", "path")
        | ("resource", "pool_resource_id")
        | ("external_reference", "connection_kind_external_id") => Some("identity"),
        _ => None,
    }
}

fn build_filter_sql(ctx: &mut QueryBuildCtx<'_>, node: &Value, depth: usize) -> Result<String, ApiError> {
    if depth > MAX_FILTER_DEPTH {
        return Err(bad_query("filter nesting exceeds maximum depth of 8"));
    }
    let obj = node
        .as_object()
        .ok_or_else(|| bad_query("filter node must be an object"))?;

    if let Some(children) = obj.get("children").and_then(Value::as_array) {
        let logic = match obj.get("logic").and_then(Value::as_str).unwrap_or("all") {
            "all" | "and" => " AND ",
            "any" | "or" => " OR ",
            other => return Err(bad_query(format!("unsupported filter logic `{other}`"))),
        };
        if children.is_empty() {
            return Ok("TRUE".to_string());
        }
        let mut parts = Vec::with_capacity(children.len());
        for ch in children {
            parts.push(build_filter_sql(ctx, ch, depth + 1)?);
        }
        return Ok(format!("({})", parts.join(logic)));
    }

    ctx.leaves += 1;
    if ctx.leaves > MAX_FILTER_LEAVES {
        return Err(bad_query("filter exceeds maximum of 20 leaf conditions"));
    }

    let field_id = obj.get("field_id").and_then(Value::as_str);
    let field_key = obj.get("field").and_then(Value::as_str);
    let field = find_field(ctx.fields, field_id, field_key)?;
    ctx.check_readable(field)?;

    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("filter leaf requires `op`"))?;
    let val = obj.get("value");

    if op == "is_empty" || op == "not_empty" {
        let neg = if op == "is_empty" { "NOT " } else { "" };
        if is_v2_extended_type(&field.field_type) {
            let a = ctx.next_alias("v");
            let ep = ctx.epoch_of(&field.field_id);
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            return Ok(format!(
                "{neg}EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep})"
            ));
        }
        let p_k = ctx.push_param(field.key.clone().into());
        return Ok(format!(
            "{neg}(r.values ? ${p_k} AND r.values->${p_k} IS NOT NULL AND r.values->>${p_k} <> '')"
        ));
    }

    let meta = meta_for_field(field)?;
    if !meta.query_ops.contains(&op) {
        return Err(op_denied(
            &field.field_id,
            format!("operator `{op}` is not supported for field type `{}`", field.field_type),
        ));
    }
    let val = val.ok_or_else(|| bad_query(format!("operator `{op}` requires `value`")))?;

    if !is_v2_extended_type(&field.field_type) {
        return build_legacy_leaf_sql(ctx, field, op, val);
    }

    build_v2_leaf_sql(ctx, field, op, val)
}

fn build_legacy_leaf_sql(
    ctx: &mut QueryBuildCtx<'_>,
    field: &FormField,
    op: &str,
    val: &Value,
) -> Result<String, ApiError> {
    let a = ctx.next_alias("idx");
    let p_key = ctx.push_param(field.key.clone().into());
    let cond = match op {
        "eq" => {
            let s = value_to_scalar_str(val)?;
            let p = ctx.push_param(s.into());
            format!("{a}.value_text = ${p}")
        }
        "neq" => {
            let s = value_to_scalar_str(val)?;
            let p = ctx.push_param(s.into());
            format!("{a}.value_text <> ${p}")
        }
        "contains" => {
            let s = value_to_scalar_str(val)?;
            let p = ctx.push_param(format!("%{s}%").into());
            format!("{a}.value_text ILIKE ${p}")
        }
        "gt" | "gte" | "lt" | "lte" => {
            let sql_op = cmp_op(op)?;
            let s = value_to_scalar_str(val)?;
            let p = ctx.push_param(s.into());
            if matches!(field.field_type.as_str(), "integer" | "number" | "amount") {
                format!("{a}.value_decimal {sql_op} ${p}::numeric")
            } else {
                format!("{a}.value_datetime {sql_op} ${p}::timestamptz")
            }
        }
        _ => return Err(op_denied(&field.field_id, format!("unsupported legacy op `{op}`"))),
    };
    Ok(format!(
        "EXISTS (SELECT 1 FROM form_record_field_index {a} WHERE {a}.record_id = r.id \
         AND {a}.form_id = r.form_id AND {a}.field_key = ${p_key} AND {cond})"
    ))
}

fn build_v2_leaf_sql(
    ctx: &mut QueryBuildCtx<'_>,
    field: &FormField,
    op: &str,
    val: &Value,
) -> Result<String, ApiError> {
    let ep = ctx.epoch_of(&field.field_id);

    match field.field_type.as_str() {
        "quantity" => {
            let cfg = field
                .quantity
                .as_ref()
                .ok_or_else(|| bad_query("missing quantity config"))?;
            let a = ctx.next_alias("q");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = if op == "between" {
                let arr = val
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| bad_query("between expects a 2-element array"))?;
                let lo = resolve_quantity_base_decimal(ctx.resolver, cfg, arr.first().unwrap_or(&Value::Null))?;
                let hi = resolve_quantity_base_decimal(ctx.resolver, cfg, arr.get(1).unwrap_or(&Value::Null))?;
                let p1 = ctx.push_param(lo.into());
                let p2 = ctx.push_param(hi.into());
                format!("{a}.n >= ${p1}::numeric AND {a}.n <= ${p2}::numeric")
            } else {
                let sql_op = cmp_op(op)?;
                let target = resolve_quantity_base_decimal(ctx.resolver, cfg, val)?;
                let p1 = ctx.push_param(target.into());
                format!("{a}.n {sql_op} ${p1}::numeric")
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "date_range" => {
            let a = ctx.next_alias("dr");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = match op {
                "contains" => {
                    let d = val
                        .as_str()
                        .ok_or_else(|| bad_query("date_range contains requires ISO date string"))?;
                    let p = ctx.push_param(d.to_string().into());
                    format!("{a}.date_span @> ${p}::date")
                }
                "overlaps" | "within" | "eq" => {
                    let s = val
                        .get("start")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("start required"))?;
                    let e = val
                        .get("end")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("end required"))?;
                    let span = format!("[{s},{e})");
                    let p = ctx.push_param(span.into());
                    let pg_op = match op {
                        "overlaps" => "&&",
                        "within" => "<@",
                        _ => "=",
                    };
                    format!("{a}.date_span {pg_op} ${p}::daterange")
                }
                _ => return Err(op_denied(&field.field_id, "unsupported date_range op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "datetime_range" => {
            let a = ctx.next_alias("dtr");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = match op {
                "contains" => {
                    let ts = val
                        .as_str()
                        .ok_or_else(|| bad_query("datetime_range contains requires RFC3339 string"))?;
                    let p = ctx.push_param(ts.to_string().into());
                    format!("{a}.ts_span @> ${p}::timestamptz")
                }
                "overlaps" | "within" | "eq" => {
                    let s = val
                        .get("start_utc")
                        .or_else(|| val.get("start"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("start required"))?;
                    let e = val
                        .get("end_utc")
                        .or_else(|| val.get("end"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("end required"))?;
                    let span = format!("[{s},{e})");
                    let p = ctx.push_param(span.into());
                    let pg_op = match op {
                        "overlaps" => "&&",
                        "within" => "<@",
                        _ => "=",
                    };
                    format!("{a}.ts_span {pg_op} ${p}::tstzrange")
                }
                _ => return Err(op_denied(&field.field_id, "unsupported datetime_range op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "duration" => {
            let a = ctx.next_alias("dur");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = if op == "between" {
                let arr = val
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| bad_query("between expects 2 duration values"))?;
                let lo = parse_duration_ms(arr.first().unwrap_or(&Value::Null))?;
                let hi = parse_duration_ms(arr.get(1).unwrap_or(&Value::Null))?;
                let p1 = ctx.push_param(lo.into());
                let p2 = ctx.push_param(hi.into());
                format!("{a}.i >= ${p1} AND {a}.i <= ${p2}")
            } else {
                let sql_op = cmp_op(op)?;
                let ms = parse_duration_ms(val)?;
                let p = ctx.push_param(ms.into());
                format!("{a}.i {sql_op} ${p}")
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "coded_value" => {
            let a = ctx.next_alias("cv");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = match op {
                "eq" => {
                    let id = coded_identity(val)?;
                    let p = ctx.push_param(id.into());
                    format!("{a}.identity = ${p}")
                }
                "in" => {
                    let arr = val.as_array().ok_or_else(|| bad_query("in requires an array"))?;
                    let ids: Vec<String> = arr.iter().map(coded_identity).collect::<Result<_, _>>()?;
                    let p = ctx.push_param(ids.into());
                    format!("{a}.identity = ANY(${p})")
                }
                "system_is" => {
                    let sys = val.as_str().ok_or_else(|| bad_query("system_is requires string"))?;
                    let p = ctx.push_param(format!("{sys}|%").into());
                    format!("{a}.identity LIKE ${p}")
                }
                _ => return Err(op_denied(&field.field_id, "unsupported coded_value op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "numeric_range" => {
            let a = ctx.next_alias("nr");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = match op {
                "contains" => {
                    let raw = val
                        .as_str()
                        .or_else(|| val.get("decimal").and_then(Value::as_str))
                        .ok_or_else(|| bad_query("numeric_range contains requires decimal string"))?;
                    Decimal::from_str(raw).map_err(|_| bad_query("invalid decimal"))?;
                    let p = ctx.push_param(raw.to_string().into());
                    format!("{a}.num_span @> ${p}::numeric")
                }
                "overlaps" | "within" | "eq" => {
                    let bounds = val.get("bounds").and_then(Value::as_str).unwrap_or("[]");
                    let lb = bounds.chars().next().unwrap_or('[');
                    let ub = bounds.chars().nth(1).unwrap_or(']');
                    let lo = val.get("min_decimal").and_then(Value::as_str).unwrap_or("");
                    let hi = val.get("max_decimal").and_then(Value::as_str).unwrap_or("");
                    let span = format!("{lb}{lo},{hi}{ub}");
                    let p = ctx.push_param(span.into());
                    let pg_op = match op {
                        "overlaps" => "&&",
                        "within" => "<@",
                        _ => "=",
                    };
                    format!("{a}.num_span {pg_op} ${p}::numrange")
                }
                _ => return Err(op_denied(&field.field_id, "unsupported numeric_range op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "percentage" => {
            let a = ctx.next_alias("pct");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = if op == "between" {
                let arr = val
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| bad_query("between expects 2 ratio strings"))?;
                let lo = parse_ratio_str(arr.first().unwrap_or(&Value::Null))?;
                let hi = parse_ratio_str(arr.get(1).unwrap_or(&Value::Null))?;
                let p1 = ctx.push_param(lo.into());
                let p2 = ctx.push_param(hi.into());
                format!("{a}.n >= ${p1}::numeric AND {a}.n <= ${p2}::numeric")
            } else {
                let sql_op = cmp_op(op)?;
                let r_str = parse_ratio_str(val)?;
                let p = ctx.push_param(r_str.into());
                format!("{a}.n {sql_op} ${p}::numeric")
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "multi_currency" => {
            let a = ctx.next_alias("mc");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = if op == "currency_is" {
                let cur = val
                    .as_str()
                    .map(str::to_ascii_uppercase)
                    .ok_or_else(|| bad_query("currency_is requires ISO currency string"))?;
                let p = ctx.push_param(cur.into());
                format!("{a}.currency = ${p}")
            } else {
                let sql_op = cmp_op(op)?;
                let obj = val.as_object().ok_or_else(|| {
                    bad_query("multi_currency comparison requires {decimal, currency} or {base_decimal, base_currency}")
                })?;
                if let (Some(bd), Some(bc)) = (
                    obj.get("base_decimal").and_then(Value::as_str),
                    obj.get("base_currency").and_then(Value::as_str),
                ) {
                    Decimal::from_str(bd).map_err(|_| bad_query("invalid base_decimal"))?;
                    let p_base_cur = ctx.push_param(bc.to_ascii_uppercase().into());
                    let p_base_amt = ctx.push_param(bd.to_string().into());
                    format!("{a}.base_currency = ${p_base_cur} AND {a}.n2 {sql_op} ${p_base_amt}::numeric")
                } else if let (Some(d), Some(c)) = (
                    obj.get("decimal").and_then(Value::as_str),
                    obj.get("currency").and_then(Value::as_str),
                ) {
                    Decimal::from_str(d).map_err(|_| bad_query("invalid decimal"))?;
                    let p_c = ctx.push_param(c.to_ascii_uppercase().into());
                    let p_d = ctx.push_param(d.to_string().into());
                    format!("{a}.currency = ${p_c} AND {a}.n {sql_op} ${p_d}::numeric")
                } else {
                    return Err(bad_query(
                        "multi_currency comparison must specify explicit currency or base_currency",
                    ));
                }
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "tree_select" => {
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            match op {
                "descendant_of" => {
                    let obj = val
                        .as_object()
                        .ok_or_else(|| bad_query("descendant_of requires {tree, version, id}"))?;
                    let tree = obj
                        .get("tree")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("tree required"))?;
                    let ver = obj
                        .get("version")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("version required"))?;
                    let anc = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_query("id required"))?;
                    let a = ctx.next_alias("tm");
                    let p_tree = ctx.push_param(tree.to_string().into());
                    let p_ver = ctx.push_param(ver.to_string().into());
                    let p_anc = ctx.push_param(anc.to_string().into());
                    // depth > 0 strictly excludes self!
                    Ok(format!(
                        "EXISTS (SELECT 1 FROM form_typed_members {a} WHERE {a}.record_id = r.id \
                         AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} \
                         AND {a}.tree_key = ${p_tree} AND {a}.tree_version = ${p_ver} \
                         AND {a}.ancestor_id = ${p_anc} AND {a}.depth > 0)"
                    ))
                }
                "has_any" => {
                    let ids = extract_tree_ids(val)?;
                    let a = ctx.next_alias("tm");
                    let p_ids = ctx.push_param(ids.into());
                    Ok(format!(
                        "EXISTS (SELECT 1 FROM form_typed_members {a} WHERE {a}.record_id = r.id \
                         AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} \
                         AND {a}.depth = 0 AND {a}.node_id = ANY(${p_ids}))"
                    ))
                }
                "has_all" => {
                    let ids = extract_tree_ids(val)?;
                    if ids.is_empty() {
                        return Ok("TRUE".to_string());
                    }
                    let mut parts = Vec::with_capacity(ids.len());
                    for nid in ids {
                        let a = ctx.next_alias("tm");
                        let p_node = ctx.push_param(nid.into());
                        parts.push(format!(
                            "EXISTS (SELECT 1 FROM form_typed_members {a} WHERE {a}.record_id = r.id \
                             AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} \
                             AND {a}.depth = 0 AND {a}.node_id = ${p_node})"
                        ));
                    }
                    Ok(format!("({})", parts.join(" AND ")))
                }
                _ => Err(op_denied(&field.field_id, "unsupported tree_select op")),
            }
        }
        "resource" => {
            let a = ctx.next_alias("res");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = match op {
                "eq" => {
                    let id = resource_identity(val)?;
                    let p = ctx.push_param(id.into());
                    format!("{a}.identity = ${p}")
                }
                "in" => {
                    let arr = val.as_array().ok_or_else(|| bad_query("in requires array"))?;
                    let ids: Vec<String> = arr.iter().map(resource_identity).collect::<Result<_, _>>()?;
                    let p = ctx.push_param(ids.into());
                    format!("{a}.identity = ANY(${p})")
                }
                "pool_is" => {
                    let pool = val.as_str().ok_or_else(|| bad_query("pool_is requires string"))?;
                    let p = ctx.push_param(format!("{pool}|%").into());
                    format!("{a}.identity LIKE ${p}")
                }
                _ => return Err(op_denied(&field.field_id, "unsupported resource op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "external_reference" => {
            let a = ctx.next_alias("ext");
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            let cond = match op {
                "eq" => {
                    let id = external_identity(val)?;
                    let p = ctx.push_param(id.into());
                    format!("{a}.identity = ${p}")
                }
                "in" => {
                    let arr = val.as_array().ok_or_else(|| bad_query("in requires array"))?;
                    let ids: Vec<String> = arr.iter().map(external_identity).collect::<Result<_, _>>()?;
                    let p = ctx.push_param(ids.into());
                    format!("{a}.identity = ANY(${p})")
                }
                "connection_is" => {
                    let conn = val.as_str().ok_or_else(|| bad_query("connection_is requires string"))?;
                    let p = ctx.push_param(format!("{conn}|%").into());
                    format!("{a}.identity LIKE ${p}")
                }
                _ => return Err(op_denied(&field.field_id, "unsupported external_reference op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_values {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} AND {cond})"
            ))
        }
        "geometry" => {
            let p_fid = ctx.push_param(field.field_id.clone().into());
            let p_ep = ctx.push_param(ep.into());
            if op == "bbox_intersects" {
                let arr = val
                    .as_array()
                    .filter(|a| a.len() == 4)
                    .ok_or_else(|| bad_query("bbox_intersects requires [minLon,minLat,maxLon,maxLat]"))?;
                let min_x = arr
                    .first()
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_query("invalid bbox"))?;
                let min_y = arr
                    .get(1)
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_query("invalid bbox"))?;
                let max_x = arr
                    .get(2)
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_query("invalid bbox"))?;
                let max_y = arr
                    .get(3)
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_query("invalid bbox"))?;
                let a = ctx.next_alias("gb");
                let p1 = ctx.push_param(max_x.into());
                let p2 = ctx.push_param(min_x.into());
                let p3 = ctx.push_param(max_y.into());
                let p4 = ctx.push_param(min_y.into());
                return Ok(format!(
                    "EXISTS (SELECT 1 FROM form_typed_geometry_bbox {a} WHERE {a}.record_id = r.id \
                     AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} \
                     AND {a}.min_lon <= ${p1} AND {a}.max_lon >= ${p2} AND {a}.min_lat <= ${p3} AND {a}.max_lat >= ${p4})"
                ));
            }
            if !ctx.postgis {
                return Err(ApiError::Coded {
                    status: 503,
                    code: "capability_unavailable",
                    message: "spatial engine (PostGIS) is required for exact geometry queries".to_string(),
                    details: Some(json!({ "capability": "postgis", "field_id": field.field_id })),
                });
            }
            let geojson_val = val.get("geojson").unwrap_or(val);
            let geojson_str = serde_json::to_string(geojson_val).map_err(|_| bad_query("invalid geojson"))?;
            let a = ctx.next_alias("gm");
            let p_gj = ctx.push_param(geojson_str.into());
            let st_fn = match op {
                "intersects" => "ST_Intersects",
                "within" => "ST_Within",
                "covers" => "ST_Covers",
                _ => return Err(op_denied(&field.field_id, "unsupported geometry op")),
            };
            Ok(format!(
                "EXISTS (SELECT 1 FROM form_typed_geometry {a} WHERE {a}.record_id = r.id \
                 AND {a}.form_id = r.form_id AND {a}.field_id = ${p_fid} AND {a}.epoch = ${p_ep} \
                 AND {st_fn}({a}.geom, ST_SetSRID(ST_GeomFromGeoJSON(${p_gj}), 4326)))"
            ))
        }
        _ => Err(op_denied(&field.field_id, "unsupported v2 field type")),
    }
}

async fn compute_metric<C: ConnectionTrait>(
    db: &C,
    ctx: &QueryBuildCtx<'_>,
    where_sql: &str,
    field: &FormField,
    spec: &TypedMetricSpec,
) -> Result<TypedMetricResult, ApiError> {
    let meta = meta_for_field(field)?;
    if !meta.aggregate_ops.contains(&spec.op.as_str()) {
        return Err(op_denied(
            &field.field_id,
            format!(
                "aggregate op `{}` is not supported for field type `{}`",
                spec.op, field.field_type
            ),
        ));
    }

    let ep = ctx.epoch_of(&field.field_id);
    let mut params = ctx.params.clone();
    let p_fid = params.len() + 1;
    params.push(field.field_id.clone().into());
    let p_ep = params.len() + 1;
    params.push(ep.into());

    // Multi-currency original-currency sum MUST partition by currency (never sum USD + GEL directly!).
    if field.field_type == "multi_currency" && spec.by.as_deref() == Some("decimal") && spec.currency.is_none() {
        let sql = format!(
            "SELECT v.currency AS part_key, COUNT(*)::bigint AS cnt, SUM(v.n)::text AS val \
             FROM form_records r \
             JOIN form_typed_values v ON v.record_id = r.id AND v.form_id = r.form_id \
               AND v.field_id = ${p_fid} AND v.epoch = ${p_ep} \
             WHERE {where_sql} AND v.n IS NOT NULL \
             GROUP BY v.currency ORDER BY v.currency ASC"
        );
        let rows = db
            .query_all(Statement::from_sql_and_values(DbBackend::Postgres, sql, params))
            .await?;
        let mut partitions = Vec::new();
        let mut total_cnt = 0_i64;
        for row in rows {
            let key: String = row.try_get("", "part_key")?;
            let cnt: i64 = row.try_get("", "cnt")?;
            let val: Option<String> = row.try_get("", "val")?;
            total_cnt += cnt;
            partitions.push(TypedMetricPartition {
                key,
                value: val,
                count: cnt,
            });
        }
        return Ok(TypedMetricResult {
            field_id: field.field_id.clone(),
            op: spec.op.clone(),
            alias: spec.alias.clone(),
            by: spec.by.clone(),
            unit: None,
            currency: None,
            value: None,
            count: total_cnt,
            partitions: Some(partitions),
        });
    }

    if spec.op == "count" {
        let sql = format!(
            "SELECT COUNT(DISTINCT r.id)::bigint AS cnt \
             FROM form_records r \
             JOIN form_typed_values v ON v.record_id = r.id AND v.form_id = r.form_id \
               AND v.field_id = ${p_fid} AND v.epoch = ${p_ep} \
             WHERE {where_sql}"
        );
        let row = db
            .query_one(Statement::from_sql_and_values(DbBackend::Postgres, sql, params))
            .await?;
        let cnt = row.and_then(|r| r.try_get::<i64>("", "cnt").ok()).unwrap_or(0);
        return Ok(TypedMetricResult {
            field_id: field.field_id.clone(),
            op: spec.op.clone(),
            alias: spec.alias.clone(),
            by: spec.by.clone(),
            unit: spec.unit.clone(),
            currency: spec.currency.clone(),
            value: Some(cnt.to_string()),
            count: cnt,
            partitions: None,
        });
    }

    // Determine exact numeric column for SUM/MIN/MAX/AVG.
    let (col_expr, extra_filter) = match field.field_type.as_str() {
        "quantity" | "percentage" => ("v.n", String::new()),
        "date_range" | "datetime_range" | "duration" => ("v.i::numeric", String::new()),
        "multi_currency" => {
            if spec.by.as_deref() == Some("decimal") {
                let cur = spec
                    .currency
                    .as_deref()
                    .ok_or_else(|| bad_query("currency is required for unpartitioned decimal metric"))?;
                let p_c = params.len() + 1;
                params.push(cur.to_ascii_uppercase().into());
                ("v.n", format!(" AND v.currency = ${p_c}"))
            } else {
                ("v.n2", String::new())
            }
        }
        _ => {
            return Err(op_denied(
                &field.field_id,
                format!("numeric metric `{}` unsupported on `{}`", spec.op, field.field_type),
            ));
        }
    };

    let sql_agg = match spec.op.as_str() {
        "sum" => format!("SUM({col_expr})"),
        "min" => format!("MIN({col_expr})"),
        "max" => format!("MAX({col_expr})"),
        "avg" => format!("AVG({col_expr})"),
        _ => return Err(op_denied(&field.field_id, "unsupported aggregate op")),
    };

    let sql = format!(
        "SELECT COUNT({col_expr})::bigint AS cnt, ({sql_agg})::text AS val \
         FROM form_records r \
         JOIN form_typed_values v ON v.record_id = r.id AND v.form_id = r.form_id \
           AND v.field_id = ${p_fid} AND v.epoch = ${p_ep} \
         WHERE {where_sql}{extra_filter}"
    );
    let row = db
        .query_one(Statement::from_sql_and_values(DbBackend::Postgres, sql, params))
        .await?;
    let cnt = row.as_ref().and_then(|r| r.try_get::<i64>("", "cnt").ok()).unwrap_or(0);
    let raw_val = row.and_then(|r| r.try_get::<Option<String>>("", "val").ok().flatten());

    // Exact unit conversion for quantity metrics if caller requested a target `unit`.
    let final_val = if let Some(val_str) = raw_val {
        if field.field_type == "quantity"
            && let Some(target_unit) = spec.unit.as_deref()
            && let Some(cfg) = field.quantity.as_ref()
        {
            if target_unit == cfg.base_unit {
                Some(normalize_decimal_str(&val_str))
            } else {
                let unit_set = ctx
                    .resolver
                    .resolve_unit_set(&cfg.unit_set)
                    .ok_or_else(|| bad_query("unit_set unavailable"))?;
                let (num, den) = unit_set
                    .factors
                    .get(target_unit)
                    .copied()
                    .ok_or_else(|| bad_query(format!("unsupported target unit `{target_unit}`")))?;
                let base_val = Decimal::from_str(&val_str).map_err(|_| ApiError::Internal)?;
                // value_in_target = base_val * den / num
                let converted = base_val
                    .checked_mul(Decimal::from(den))
                    .and_then(|v| v.checked_div(Decimal::from(num)))
                    .ok_or(ApiError::Internal)?;
                Some(converted.normalize().to_string())
            }
        } else {
            Some(normalize_decimal_str(&val_str))
        }
    } else {
        None
    };

    Ok(TypedMetricResult {
        field_id: field.field_id.clone(),
        op: spec.op.clone(),
        alias: spec.alias.clone(),
        by: spec.by.clone(),
        unit: spec.unit.clone(),
        currency: spec.currency.clone(),
        value: final_val,
        count: cnt,
        partitions: None,
    })
}

async fn compute_groups<C: ConnectionTrait>(
    db: &C,
    ctx: &QueryBuildCtx<'_>,
    where_sql: &str,
    specs: &[TypedGroupSpec],
) -> Result<Vec<TypedGroupBucket>, ApiError> {
    if specs.len() > 4 {
        return Err(bad_query("at most 4 group_by fields are supported"));
    }
    let mut params = ctx.params.clone();
    let mut joins = Vec::new();
    let mut select_cols = Vec::new();
    let mut group_cols = Vec::new();
    let mut col_names = Vec::new();

    for (idx, spec) in specs.iter().enumerate() {
        let field = find_field(ctx.fields, spec.field_id.as_deref(), spec.field.as_deref())?;
        ctx.check_readable(field)?;
        let meta = meta_for_field(field)?;
        if meta.group_keys.is_empty() {
            return Err(op_denied(
                &field.field_id,
                format!("field type `{}` cannot be grouped", field.field_type),
            ));
        }
        let alias = format!("grp_{idx}");
        let col_alias = format!("g_{idx}");
        let ep = ctx.epoch_of(&field.field_id);
        let p_fid = params.len() + 1;
        params.push(field.field_id.clone().into());
        let p_ep = params.len() + 1;
        params.push(ep.into());

        if field.field_type == "tree_select" {
            joins.push(format!(
                "LEFT JOIN form_typed_members {alias} ON {alias}.record_id = r.id \
                 AND {alias}.form_id = r.form_id AND {alias}.field_id = ${p_fid} AND {alias}.epoch = ${p_ep} \
                 AND {alias}.depth = 0"
            ));
            select_cols.push(format!("{alias}.node_id AS {col_alias}"));
            group_cols.push(format!("{alias}.node_id"));
        } else {
            joins.push(format!(
                "LEFT JOIN form_typed_values {alias} ON {alias}.record_id = r.id \
                 AND {alias}.form_id = r.form_id AND {alias}.field_id = ${p_fid} AND {alias}.epoch = ${p_ep}"
            ));
            let col = match field.field_type.as_str() {
                "multi_currency" => "currency",
                "quantity" => "unit",
                _ => "identity",
            };
            select_cols.push(format!("{alias}.{col} AS {col_alias}"));
            group_cols.push(format!("{alias}.{col}"));
        }
        col_names.push((col_alias, field.field_id.clone()));
    }

    let sql = format!(
        "SELECT {}, COUNT(DISTINCT r.id)::bigint AS cnt \
         FROM form_records r {} WHERE {where_sql} GROUP BY {} ORDER BY cnt DESC LIMIT 200",
        select_cols.join(", "),
        joins.join(" "),
        group_cols.join(", ")
    );
    let rows = db
        .query_all(Statement::from_sql_and_values(DbBackend::Postgres, sql, params))
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut group = BTreeMap::new();
        for (col_alias, fid) in &col_names {
            let v: Option<String> = row.try_get("", col_alias)?;
            group.insert(fid.clone(), v);
        }
        let count: i64 = row.try_get("", "cnt")?;
        out.push(TypedGroupBucket { group, count });
    }
    Ok(out)
}

fn normalize_decimal_str(raw: &str) -> String {
    Decimal::from_str(raw).map_or_else(|_| raw.to_string(), |d| d.normalize().to_string())
}

fn cmp_op(op: &str) -> Result<&'static str, ApiError> {
    match op {
        "eq" => Ok("="),
        "lt" => Ok("<"),
        "lte" => Ok("<="),
        "gt" => Ok(">"),
        "gte" => Ok(">="),
        _ => Err(bad_query(format!("unsupported comparison operator `{op}`"))),
    }
}

fn value_to_scalar_str(v: &Value) -> Result<String, ApiError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(bad_query("expected scalar filter value")),
    }
}

fn resolve_quantity_base_decimal(
    resolver: &ScopedCatalogResolver,
    cfg: &super::schema::QuantityFieldConfig,
    val: &Value,
) -> Result<String, ApiError> {
    let obj = val
        .as_object()
        .ok_or_else(|| bad_query("quantity filter value must be {\"decimal\": ..., \"unit\": ...}"))?;
    let raw_dec = obj
        .get("decimal")
        .ok_or_else(|| bad_query("quantity filter requires decimal"))?;
    let dec = parse_strict_decimal_value(raw_dec).map_err(|_| bad_query("invalid quantity decimal"))?;
    let unit = obj
        .get("unit")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("quantity filter requires unit"))?;
    if !cfg.units.iter().any(|u| u == unit) {
        return Err(bad_query(format!("unit `{unit}` is not allowed for this field")));
    }
    let unit_set = resolver
        .resolve_unit_set(&cfg.unit_set)
        .ok_or_else(|| bad_query("unit_set not found"))?;
    let &(num, den) = unit_set
        .factors
        .get(unit)
        .ok_or_else(|| bad_query(format!("unit `{unit}` not in unit_set")))?;
    convert_exact_to_scale(&dec, num, den, cfg.scale).map_err(|_| bad_query("quantity conversion loses precision"))
}

fn parse_duration_ms(val: &Value) -> Result<i64, ApiError> {
    if let Some(ms) = val.as_i64() {
        return Ok(ms);
    }
    if let Some(s) = val.as_str() {
        return s.parse::<i64>().map_err(|_| bad_query("invalid duration ms"));
    }
    if let Some(s) = val.get("ms").and_then(Value::as_str) {
        return s.parse::<i64>().map_err(|_| bad_query("invalid duration ms"));
    }
    Err(bad_query("duration value must be integer ms or {\"ms\": \"...\"}"))
}

fn parse_ratio_str(val: &Value) -> Result<String, ApiError> {
    let raw = val
        .as_str()
        .or_else(|| val.get("ratio").and_then(Value::as_str))
        .ok_or_else(|| bad_query("percentage filter requires ratio decimal string"))?;
    Decimal::from_str(raw).map_err(|_| bad_query("invalid ratio decimal"))?;
    Ok(raw.to_string())
}

fn coded_identity(val: &Value) -> Result<String, ApiError> {
    let obj = val
        .as_object()
        .ok_or_else(|| bad_query("coded_value filter requires {system, version, code}"))?;
    let sys = obj
        .get("system")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("system required"))?;
    let ver = obj
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("version required"))?;
    let code = obj
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("code required"))?;
    Ok(format!("{sys}|{ver}|{code}"))
}

fn resource_identity(val: &Value) -> Result<String, ApiError> {
    let obj = val
        .as_object()
        .ok_or_else(|| bad_query("resource filter requires {pool, resource_id}"))?;
    let pool = obj
        .get("pool")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("pool required"))?;
    let rid = obj
        .get("resource_id")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("resource_id required"))?;
    Ok(format!("{pool}|{rid}"))
}

fn external_identity(val: &Value) -> Result<String, ApiError> {
    let obj = val
        .as_object()
        .ok_or_else(|| bad_query("external_reference filter requires {connection, kind, external_id}"))?;
    let conn = obj
        .get("connection")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("connection required"))?;
    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("kind required"))?;
    let ext_id = obj
        .get("external_id")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_query("external_id required"))?;
    Ok(format!("{conn}|{kind}|{ext_id}"))
}

fn extract_tree_ids(val: &Value) -> Result<Vec<String>, ApiError> {
    let arr = val
        .as_array()
        .or_else(|| val.get("ids").and_then(Value::as_array))
        .ok_or_else(|| bad_query("tree_select filter requires array of node ids"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| bad_query("tree node id must be string"))
        })
        .collect()
}
