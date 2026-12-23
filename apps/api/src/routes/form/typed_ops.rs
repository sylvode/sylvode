//! Typed record query, projection backfill, and business migration HTTP handlers (`B06–B09`).

use axum::{
    Extension, Json,
    extract::{Path, State},
    response::IntoResponse,
};
use platform::{app::AppState, auth::JwtClaims};
use sea_orm::TransactionTrait;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::{
    ApiError, ApiResponse, BotAuthContext, denied_read_field_keys, find_form, form_record_scope, require_form_action,
};
use crate::forms::{
    projection_backfill::{
        approve_business_migration, preview_business_migration, start_backfill_job, step_backfill_job,
    },
    read_policy::RecordReadPolicy,
    typed_projections::load_scoped_catalog_resolver,
    typed_query::{TypedQueryRequest, execute_typed_query},
};

/// `POST /api/v1/forms/{form_id}/records/query`: contract v2 typed filter, sort, group & metrics.
pub async fn query_form_records(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(form_id): Path<Uuid>,
    Json(req): Json<TypedQueryRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let form = find_form(&state, form_id).await?;
    let (actor_id, role, _) =
        require_form_action(&state, &claims, bot.as_ref().map(|b| &b.0), &form, "form.view").await?;
    let denied = denied_read_field_keys(&state, form.id, &role).await?;
    let policy = RecordReadPolicy::new(form.title_template.clone(), denied, std::collections::BTreeSet::new());
    let guard = policy.query_guard();
    let resolver = load_scoped_catalog_resolver(&state.db, form.workspace_id, form.project_id).await?;

    let (scope_sql, scope_params) = if form_record_scope(&state, form.id, &role).await? == "owned" {
        (
            Some("r.owner_principal = jsonb_build_object('kind','user','id',$1::uuid)"),
            vec![actor_id.into()],
        )
    } else {
        (None, Vec::new())
    };

    let mut result = execute_typed_query(
        &state.db,
        form.project_id,
        form.id,
        &form.schema,
        &guard,
        &resolver,
        scope_sql,
        scope_params,
        &req,
    )
    .await?;

    // Enforce field-level read policy on every returned row & rendered title.
    for row in &mut result.items {
        let orig_title = std::mem::take(&mut row.title);
        row.title = policy.title(row.id, orig_title, &row.values);
        let orig_vals = std::mem::take(&mut row.values);
        row.values = policy.values(orig_vals);
    }

    Ok(ApiResponse::success(result))
}

#[derive(Debug, Deserialize)]
pub struct StartBackfillRequest {
    pub field_id: String,
    #[serde(default = "default_step_now")]
    pub step_immediately: bool,
    #[serde(default = "default_batch_size")]
    pub batch_size: i64,
}

const fn default_step_now() -> bool {
    true
}
const fn default_batch_size() -> i64 {
    500
}

/// `POST /api/v1/forms/{form_id}/projections/backfill`: starts (and optionally steps) an epoch backfill.
pub async fn start_form_projection_backfill(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(form_id): Path<Uuid>,
    Json(req): Json<StartBackfillRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let form = find_form(&state, form_id).await?;
    let (actor_id, _, _) =
        require_form_action(&state, &claims, bot.as_ref().map(|b| &b.0), &form, "form.design").await?;
    let tx = state.db.begin().await?;
    let mut job = start_backfill_job(
        &tx,
        form.workspace_id,
        form.project_id,
        form.id,
        &req.field_id,
        form.schema_version,
        Some(actor_id),
    )
    .await?;
    if req.step_immediately {
        job = step_backfill_job(&tx, job.id, &form.schema, req.batch_size).await?;
    }
    tx.commit().await?;
    Ok(ApiResponse::success(job))
}

#[derive(Debug, Deserialize)]
pub struct PreviewBusinessMigrationRequest {
    pub mapping: Value,
    #[serde(default = "default_comp_policy")]
    pub compensation_policy: String,
}

fn default_comp_policy() -> String {
    "readonly_fallback".to_string()
}

/// `POST /api/v1/forms/{form_id}/migrations/preview`: samples rows and builds a digest-bound migration preview.
pub async fn preview_form_business_migration(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(form_id): Path<Uuid>,
    Json(req): Json<PreviewBusinessMigrationRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let form = find_form(&state, form_id).await?;
    let (actor_id, _, _) =
        require_form_action(&state, &claims, bot.as_ref().map(|b| &b.0), &form, "form.design").await?;
    let tx = state.db.begin().await?;
    let record = preview_business_migration(
        &tx,
        form.workspace_id,
        form.project_id,
        form.id,
        form.schema_version,
        req.mapping,
        &req.compensation_policy,
        Some(actor_id),
    )
    .await?;
    tx.commit().await?;
    Ok(ApiResponse::success(record))
}

#[derive(Debug, Deserialize)]
pub struct ApproveBusinessMigrationRequest {
    pub preview_digest: String,
}

/// `POST /api/v1/forms/{form_id}/migrations/{migration_id}/approve`: human-only approval bound to preview digest.
pub async fn approve_form_business_migration(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path((form_id, migration_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<ApproveBusinessMigrationRequest>,
) -> Result<impl IntoResponse, ApiError> {
    if bot.is_some() {
        return Err(ApiError::Forbidden(
            "business migration approval requires a human session".to_string(),
        ));
    }
    let form = find_form(&state, form_id).await?;
    let (actor_id, _, _) = require_form_action(&state, &claims, None, &form, "form.design").await?;
    let tx = state.db.begin().await?;
    approve_business_migration(&tx, migration_id, form.id, &req.preview_digest, actor_id).await?;
    tx.commit().await?;
    Ok(ApiResponse::success(serde_json::json!({
        "migration_id": migration_id,
        "status": "approved",
    })))
}

#[derive(Debug, Deserialize)]
pub struct FieldOptionsRequest {
    pub field_id: String,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub cursor: Option<usize>,
    #[serde(default = "default_options_limit")]
    pub limit: usize,
    #[serde(default)]
    pub context: Value,
}

const fn default_options_limit() -> usize {
    20
}

/// `POST /api/v1/forms/{form_id}/field-options`: paginated tenant-scoped options for any field (`A01`).
pub async fn field_options_form(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(form_id): Path<Uuid>,
    Json(req): Json<FieldOptionsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let form = find_form(&state, form_id).await?;
    let (_actor_id, role, _) =
        require_form_action(&state, &claims, bot.as_ref().map(|b| &b.0), &form, "form.view").await?;
    let fields = crate::forms::schema::parse_fields(&form.schema).map_err(ApiError::BadRequest)?;
    let field = fields
        .iter()
        .find(|f| f.field_id == req.field_id)
        .ok_or_else(|| ApiError::NotFound(format!("field `{}` not found", req.field_id)))?;
    crate::forms::permissions::ensure_field_read_policy_allows(&state, form.id, &role, &field.key).await?;

    let resolver = load_scoped_catalog_resolver(&state.db, form.workspace_id, form.project_id).await?;
    let q_lower = req.q.as_deref().map(str::to_ascii_lowercase);
    let mut items: Vec<Value> = Vec::new();
    let mut source_revision = format!("schema@{}", form.schema_version);

    match field.field_type.as_str() {
        "quantity" => {
            if let Some(cfg) = field.quantity.as_ref() {
                source_revision.clone_from(&cfg.unit_set);
                for u in &cfg.units {
                    items.push(serde_json::json!({ "unit": u, "label": u, "dimension": cfg.dimension }));
                }
            }
        }
        "numeric_range" => {
            if let Some(cfg) = field.numeric_range.as_ref() {
                source_revision.clone_from(&cfg.unit_set);
                for u in &cfg.units {
                    items.push(serde_json::json!({ "unit": u, "label": u, "dimension": cfg.dimension }));
                }
            }
        }
        "coded_value" => {
            if let Some(cfg) = field.coded_value.as_ref() {
                for sys in &cfg.systems {
                    for ver in &cfg.versions {
                        source_revision = format!("{sys}@{ver}");
                        let Some(map) = resolver.codes.get(&(sys.clone(), ver.clone())) else {
                            continue;
                        };
                        items.extend(
                            map.iter()
                                .filter(|(_, (_, active))| *active)
                                .map(|(code, (display, _))| {
                                    serde_json::json!({
                                        "system": sys,
                                        "version": ver,
                                        "code": code,
                                        "label": display,
                                    })
                                }),
                        );
                    }
                }
            }
        }
        "tree_select" => {
            if let Some(cfg) = field.tree_select.as_ref() {
                source_revision = format!("{}@{}", cfg.tree, cfg.version);
                if let Some(tree) = resolver.trees.get(&(cfg.tree.clone(), cfg.version.clone())) {
                    for node in tree.nodes.values() {
                        if node.parent.as_deref() == req.parent_id.as_deref() {
                            items.push(serde_json::json!({
                                "id": node.id,
                                "parent_id": node.parent,
                                "label": node.label,
                                "leaf": tree.is_leaf(&node.id),
                            }));
                        }
                    }
                }
            }
        }
        "resource" => {
            if let Some(cfg) = field.resource.as_ref() {
                source_revision = format!("pool@{}", cfg.pool);
                for ((pool, rid), (kind, label, rev, active)) in &resolver.resources {
                    if pool == &cfg.pool && *active && cfg.kinds.iter().any(|k| k == kind) {
                        items.push(serde_json::json!({
                            "pool": pool,
                            "resource_id": rid,
                            "kind": kind,
                            "label": label,
                            "revision": rev,
                        }));
                    }
                }
            }
        }
        "multi_currency" => {
            if let Some(cfg) = field.multi_currency.as_ref() {
                let target_cur = req
                    .context
                    .get("currency")
                    .and_then(Value::as_str)
                    .map(str::to_ascii_uppercase);
                for q in &resolver.quotes {
                    if q.to_currency == cfg.base_currency
                        && cfg.currencies.iter().any(|c| c == &q.from_currency)
                        && target_cur.as_ref().is_none_or(|tc| tc == &q.from_currency)
                    {
                        items.push(serde_json::json!({
                            "quote_id": q.id,
                            "from_currency": q.from_currency,
                            "to_currency": q.to_currency,
                            "rate": q.rate,
                            "effective_at": q.effective_at,
                            "source": q.source,
                        }));
                    }
                }
            }
        }
        "external_reference" => {
            if let Some(cfg) = field.external_reference.as_ref() {
                source_revision = format!("connection@{}", cfg.connection);
                for ((conn, kind, ext_id), (label, rev, verified, _exp)) in &resolver.externals {
                    if conn == &cfg.connection && *verified && cfg.kinds.iter().any(|k| k == kind) {
                        items.push(serde_json::json!({
                            "connection": conn,
                            "kind": kind,
                            "external_id": ext_id,
                            "label": label,
                            "revision": rev,
                        }));
                    }
                }
            }
        }
        _ => {
            for opt in &field.options {
                if !field.option_disabled.contains(opt) && !field.option_archived.contains(opt) {
                    items.push(serde_json::json!({ "value": opt, "label": opt }));
                }
            }
        }
    }

    if let Some(q) = q_lower {
        items.retain(|it| it.to_string().to_ascii_lowercase().contains(&q));
    }
    items.sort_by_key(Value::to_string);

    let limit = req.limit.clamp(1, 100);
    let start = req.cursor.unwrap_or(0).min(items.len());
    let end = (start + limit).min(items.len());
    let page_items: Vec<Value> = items.get(start..end).map_or_default(<[Value]>::to_vec);
    let next_cursor = (end < items.len()).then_some(end);
    let expires_at = (time::OffsetDateTime::now_utc() + time::Duration::minutes(5))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();

    Ok(ApiResponse::success(serde_json::json!({
        "field_id": field.field_id,
        "field_type": field.field_type,
        "items": page_items,
        "next_cursor": next_cursor,
        "source_revision": source_revision,
        "expires_at": expires_at,
    })))
}
