//! Industry domain discovery, preview, and transactional action routes (`A08`).

use api::{industry, middleware};
use axum::{
    Router, middleware as axum_middleware,
    routing::{get, post},
};
use platform::app::AppState;

pub(super) fn routes(auth_state: &AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_id}/industry",
            get(industry::endpoints::describe_project_industry).route_layer(axum_middleware::from_fn_with_state(
                auth_state.clone(),
                middleware::bot_auth::bot_or_user_auth_middleware,
            )),
        )
        .route(
            "/api/v1/projects/{project_id}/industry/preview",
            post(industry::endpoints::preview_industry_action).route_layer(axum_middleware::from_fn_with_state(
                auth_state.clone(),
                middleware::bot_auth::bot_or_user_auth_middleware,
            )),
        )
        .route(
            "/api/v1/projects/{project_id}/industry/requests",
            post(industry::endpoints::request_industry_action).route_layer(axum_middleware::from_fn_with_state(
                auth_state.clone(),
                middleware::bot_auth::bot_or_user_auth_middleware,
            )),
        )
        .route(
            "/api/v1/projects/{project_id}/industry/commands/{idempotency_key}",
            get(industry::endpoints::get_industry_command_receipt).route_layer(axum_middleware::from_fn_with_state(
                auth_state.clone(),
                middleware::bot_auth::bot_or_user_auth_middleware,
            )),
        )
}
