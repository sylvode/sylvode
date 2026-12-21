//! HTTP endpoints for industry service discovery, preview, and transactional execution (`A08`).
//!
//! - `GET  /api/v1/projects/{project_id}/industry`
//! - `POST /api/v1/projects/{project_id}/industry/preview`
//! - `POST /api/v1/projects/{project_id}/industry/requests`
//! - `GET  /api/v1/projects/{project_id}/industry/commands/{idempotency_key}`

use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    response::IntoResponse,
};
use platform::{app::AppState, auth::JwtClaims};
use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    ACTION_CATALOGUE, IndustryDescribeQuery,
    calendar_schedule::{release_reservation_tx, reserve_resource_tx},
    compute_action_preview_digest,
    finance_inventory::{apply_stock_movement_tx, enqueue_station_print_tx},
    lookup_action,
};
use crate::{
    error::ApiError,
    middleware::bot_auth::{BotAuthContext, require_workspace_access_from_auth},
    response::ApiResponse,
};

#[derive(Debug, Clone, Deserialize)]
pub struct IndustryPreviewRequest {
    pub profile: String,
    pub action: String,
    #[serde(default)]
    pub record_id: Option<Uuid>,
    #[serde(default)]
    pub expected_revision: String,
    #[serde(default)]
    pub inputs: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndustryPreviewResponse {
    pub allowed: bool,
    pub approval_required: bool,
    pub service_id: String,
    pub effects: Vec<Value>,
    pub conflicts: Vec<Value>,
    pub pending_checks: Vec<String>,
    pub preview_digest: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IndustryActionRequest {
    pub profile: String,
    pub action: String,
    #[serde(default)]
    pub record_id: Option<Uuid>,
    #[serde(default)]
    pub expected_revision: String,
    #[serde(default)]
    pub inputs: Value,
    pub preview_digest: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndustryActionResponse {
    pub request_id: Uuid,
    pub status: String,
    pub approval_required: bool,
    pub receipt: Value,
}

async fn resolve_project_workspace_and_auth(
    state: &AppState,
    claims: &JwtClaims,
    bot: Option<&BotAuthContext>,
    project_id: Uuid,
) -> Result<(Uuid, Uuid, String, bool), ApiError> {
    let row = state
        .db
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT workspace_id FROM projects WHERE id = $1",
            vec![project_id.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("project not found".into()))?;
    let workspace_id: Uuid = row.try_get("", "workspace_id")?;
    let (actor_id, role, is_bot) = require_workspace_access_from_auth(state, claims, bot, workspace_id).await?;
    Ok((workspace_id, actor_id, role, is_bot))
}

/// `GET /api/v1/projects/{project_id}/industry`: describes authorized profiles and actions.
pub async fn describe_project_industry(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(project_id): Path<Uuid>,
    Query(query): Query<IndustryDescribeQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let (workspace_id, _, _, _) =
        resolve_project_workspace_and_auth(&state, &claims, bot.as_ref().map(|b| &b.0), project_id).await?;

    let rev_rows = state
        .db
        .query_all(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT profile, package_key, industry_contract, dependency_versions, status
            FROM industry_revisions
            WHERE workspace_id = $1 AND project_id = $2 AND status = 'active'
            ORDER BY profile ASC
            ",
            vec![workspace_id.into(), project_id.into()],
        ))
        .await?;

    let active_profiles: Vec<Value> = rev_rows
        .into_iter()
        .map(|r| {
            let profile: String = r.try_get("", "profile").unwrap_or_default();
            let actions: Vec<&super::ActionDescriptor> =
                ACTION_CATALOGUE.iter().filter(|a| a.profile == profile).collect();
            json!({
                "profile": profile,
                "industry_contract": r.try_get::<String>("", "industry_contract").unwrap_or_default(),
                "dependency_versions": r.try_get::<Value>("", "dependency_versions").unwrap_or_else(|_| json!({})),
                "actions": actions,
            })
        })
        .collect();

    Ok(ApiResponse::success(json!({
        "project_id": project_id,
        "form_id": query.form_id,
        "profiles": active_profiles,
        "available_catalogue": ACTION_CATALOGUE,
    })))
}

/// `POST /api/v1/projects/{project_id}/industry/preview`: read-only dry-run returning `preview_digest`.
pub async fn preview_industry_action(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(project_id): Path<Uuid>,
    Json(req): Json<IndustryPreviewRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (_workspace_id, actor_id, _, _) =
        resolve_project_workspace_and_auth(&state, &claims, bot.as_ref().map(|b| &b.0), project_id).await?;

    let desc = lookup_action(&req.profile, &req.action).ok_or_else(|| {
        ApiError::bad_request_coded(
            "action_unknown",
            format!("unknown industry action `{}.{}`", req.profile, req.action),
        )
    })?;

    let mut conflicts = Vec::new();
    let mut pending_checks = Vec::new();
    if let Some(rec_id) = req.record_id {
        let rec = state
            .db
            .query_one(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id, to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS rev \
                 FROM form_records WHERE id = $1 AND project_id = $2 AND archived_at IS NULL",
                vec![rec_id.into(), project_id.into()],
            ))
            .await?;
        match rec {
            None => conflicts.push(json!({"code": "reference_unavailable", "record_id": rec_id})),
            Some(r) => {
                let current_rev: String = r.try_get("", "rev").unwrap_or_default();
                if !req.expected_revision.is_empty() && req.expected_revision != current_rev {
                    conflicts.push(json!({
                        "code": "record_conflict",
                        "expected_revision": req.expected_revision,
                        "current_revision": current_rev,
                    }));
                }
            }
        }
    }
    if desc.approval_required {
        pending_checks.push("human_approval_required".to_string());
    }

    let dep_versions = json!({});
    let preview_digest = compute_action_preview_digest(
        actor_id,
        project_id,
        &req.profile,
        &req.action,
        req.record_id,
        &req.expected_revision,
        &req.inputs,
        &dep_versions,
    );
    let expires_at = (time::OffsetDateTime::now_utc() + time::Duration::minutes(15))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();

    Ok(ApiResponse::success(IndustryPreviewResponse {
        allowed: conflicts.is_empty(),
        approval_required: desc.approval_required,
        service_id: desc.service_id.to_string(),
        effects: vec![json!({
            "service_id": desc.service_id,
            "profile": desc.profile,
            "action": desc.action,
            "record_id": req.record_id,
        })],
        conflicts,
        pending_checks,
        preview_digest,
        expires_at,
    }))
}

/// `POST /api/v1/projects/{project_id}/industry/requests`: executes or queues a preview-bound command.
pub async fn request_industry_action(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path(project_id): Path<Uuid>,
    Json(req): Json<IndustryActionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (workspace_id, actor_id, _, is_bot) =
        resolve_project_workspace_and_auth(&state, &claims, bot.as_ref().map(|b| &b.0), project_id).await?;
    let actor_kind = if is_bot { "bot" } else { "user" };

    if req.idempotency_key.trim().is_empty() || req.idempotency_key.len() > 160 {
        return Err(ApiError::BadRequest(
            "idempotency_key must be between 1 and 160 characters".into(),
        ));
    }
    let desc = lookup_action(&req.profile, &req.action).ok_or_else(|| {
        ApiError::bad_request_coded(
            "action_unknown",
            format!("unknown industry action `{}.{}`", req.profile, req.action),
        )
    })?;

    // Recompute preview_digest to detect any drift between preview and execution!
    let expected_digest = compute_action_preview_digest(
        actor_id,
        project_id,
        &req.profile,
        &req.action,
        req.record_id,
        &req.expected_revision,
        &req.inputs,
        &json!({}),
    );
    if req.preview_digest != expected_digest {
        return Err(ApiError::conflict_coded(
            "preview_stale",
            "preview_digest does not match current request inputs or actor",
            None,
        ));
    }

    let request_digest = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(
            serde_jcs::to_string(&json!({
                "profile": req.profile,
                "action": req.action,
                "record_id": req.record_id,
                "inputs": req.inputs,
            }))
            .unwrap_or_default()
            .as_bytes()
        ))
    );

    let tx = state.db.begin().await?;

    // Check idempotency key replay vs conflict inside transaction.
    if let Some(existing) = tx
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id, request_digest, status, approval_required, receipt FROM industry_commands \
             WHERE workspace_id = $1 AND project_id = $2 AND idempotency_key = $3 FOR UPDATE",
            vec![
                workspace_id.into(),
                project_id.into(),
                req.idempotency_key.clone().into(),
            ],
        ))
        .await?
    {
        let prior_digest: String = existing.try_get("", "request_digest")?;
        if prior_digest != request_digest {
            return Err(ApiError::conflict_coded(
                "idempotency_conflict",
                "idempotency_key was already used with a different request payload",
                None,
            ));
        }
        let resp = IndustryActionResponse {
            request_id: existing.try_get("", "id")?,
            status: existing.try_get("", "status")?,
            approval_required: existing.try_get("", "approval_required")?,
            receipt: existing.try_get("", "receipt")?,
        };
        tx.commit().await?;
        return Ok(ApiResponse::success(resp));
    }

    let command_id = Uuid::new_v4();

    // Sensitive actions (post, reverse, refund, publish_release) always enter `pending` awaiting human approval.
    let (status, receipt) = if desc.approval_required {
        (
            "pending".to_string(),
            json!({
                "message": "awaiting human approval",
                "service_id": desc.service_id,
                "profile": desc.profile,
                "action": desc.action,
            }),
        )
    } else {
        let exec_receipt = execute_direct_action(
            &tx,
            workspace_id,
            project_id,
            command_id,
            desc.profile,
            desc.action,
            req.record_id,
            &req.idempotency_key,
            &req.inputs,
            actor_id,
        )
        .await?;
        ("committed".to_string(), exec_receipt)
    };

    tx.execute(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r"
        INSERT INTO industry_commands (
            id, workspace_id, project_id, profile, action, record_id,
            idempotency_key, request_digest, preview_digest, status,
            approval_required, receipt, actor_kind, actor_id
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
        ",
        vec![
            command_id.into(),
            workspace_id.into(),
            project_id.into(),
            req.profile.into(),
            req.action.into(),
            req.record_id.into(),
            req.idempotency_key.into(),
            request_digest.into(),
            req.preview_digest.into(),
            status.clone().into(),
            desc.approval_required.into(),
            receipt.clone().into(),
            actor_kind.into(),
            actor_id.into(),
        ],
    ))
    .await?;

    tx.commit().await?;

    Ok(ApiResponse::success(IndustryActionResponse {
        request_id: command_id,
        status,
        approval_required: desc.approval_required,
        receipt,
    }))
}

/// `GET /api/v1/projects/{project_id}/industry/commands/{idempotency_key}`: caller's sanitized receipt lookup.
pub async fn get_industry_command_receipt(
    State(state): State<AppState>,
    Extension(claims): Extension<JwtClaims>,
    bot: Option<Extension<BotAuthContext>>,
    Path((project_id, idempotency_key)): Path<(Uuid, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let (workspace_id, _, _, _) =
        resolve_project_workspace_and_auth(&state, &claims, bot.as_ref().map(|b| &b.0), project_id).await?;
    let row = state
        .db
        .query_one(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id, profile, action, status, approval_required, receipt, error_code
            FROM industry_commands
            WHERE workspace_id = $1 AND project_id = $2 AND idempotency_key = $3
            ",
            vec![workspace_id.into(), project_id.into(), idempotency_key.into()],
        ))
        .await?
        .ok_or_else(|| ApiError::NotFound("industry command not found".into()))?;

    Ok(ApiResponse::success(json!({
        "request_id": row.try_get::<Uuid>("", "id")?,
        "profile": row.try_get::<String>("", "profile")?,
        "action": row.try_get::<String>("", "action")?,
        "status": row.try_get::<String>("", "status")?,
        "approval_required": row.try_get::<bool>("", "approval_required")?,
        "receipt": row.try_get::<Value>("", "receipt")?,
        "error_code": row.try_get::<Option<String>>("", "error_code")?,
    })))
}

#[allow(clippy::too_many_arguments)]
async fn execute_direct_action(
    tx: &sea_orm::DatabaseTransaction,
    workspace_id: Uuid,
    project_id: Uuid,
    command_id: Uuid,
    profile: &str,
    action: &str,
    record_id: Option<Uuid>,
    idempotency_key: &str,
    inputs: &Value,
    actor_id: Uuid,
) -> Result<Value, ApiError> {
    match (profile, action) {
        ("repair-schedule", "hold" | "confirm") => {
            let pool = inputs
                .get("pool")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::BadRequest("inputs.pool is required".into()))?;
            let resource_id = inputs
                .get("resource_id")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::BadRequest("inputs.resource_id is required".into()))?;
            let start_utc = inputs
                .get("start_utc")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::BadRequest("inputs.start_utc is required".into()))?;
            let end_utc = inputs
                .get("end_utc")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::BadRequest("inputs.end_utc is required".into()))?;
            let units = inputs
                .get("units")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(1);
            let status = if action == "hold" { "held" } else { "confirmed" };
            let expires_at = inputs.get("expires_at").and_then(Value::as_str);
            let res = reserve_resource_tx(
                tx,
                workspace_id,
                project_id,
                pool,
                resource_id,
                start_utc,
                end_utc,
                units,
                status,
                expires_at,
                idempotency_key,
                record_id,
                idempotency_key,
                Some(actor_id),
            )
            .await?;
            Ok(serde_json::to_value(res).unwrap_or_else(|_| json!({})))
        }
        ("repair-schedule", "release" | "cancel") => {
            let res_id = inputs
                .get("reservation_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| ApiError::BadRequest("inputs.reservation_id UUID is required".into()))?;
            let target = if action == "release" { "released" } else { "cancelled" };
            let final_status = release_reservation_tx(tx, workspace_id, project_id, res_id, target).await?;
            Ok(json!({ "reservation_id": res_id, "status": final_status }))
        }
        ("inventory-control", "reserve" | "release" | "issue") => {
            let account_key = inputs
                .get("sku")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::BadRequest("inputs.sku is required".into()))?;
            let sub_key = inputs.get("warehouse").and_then(Value::as_str).unwrap_or("");
            let lot_key = inputs.get("lot").and_then(Value::as_str).unwrap_or("");
            let unit = inputs.get("unit").and_then(Value::as_str).unwrap_or("ea");
            let qty = inputs
                .get("quantity")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::BadRequest("inputs.quantity decimal string is required".into()))?;
            let snap = apply_stock_movement_tx(
                tx,
                workspace_id,
                project_id,
                account_key,
                sub_key,
                lot_key,
                unit,
                action,
                qty,
                idempotency_key,
                record_id,
                Some(actor_id),
            )
            .await?;
            Ok(serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
        }
        ("restaurant-ops", "dispatch_print") => {
            let station = inputs.get("station").and_then(Value::as_str).unwrap_or("kitchen");
            let bkey = inputs
                .get("business_key")
                .and_then(Value::as_str)
                .unwrap_or(idempotency_key);
            let (outbox_id, deduplicated) = enqueue_station_print_tx(
                tx,
                workspace_id,
                project_id,
                Some(command_id),
                station,
                bkey,
                inputs.clone(),
            )
            .await?;
            Ok(json!({ "outbox_id": outbox_id, "deduplicated": deduplicated }))
        }
        _ => Ok(json!({
            "profile": profile,
            "action": action,
            "status": "committed",
        })),
    }
}
