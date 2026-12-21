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
