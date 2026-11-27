//! The dashboard JSON API, mounted at `/api`.

#[cfg(feature = "push")]
mod push;
mod sessions;
mod tool_calls;
mod tools;

use axum::{
    Json, Router,
    extract::State,
    middleware,
    routing::{get, post},
};
use serde_json::{Value, json};

use crate::{
    auth::{CurrentUser, csrf_guard},
    error::{AppError, AppResult},
    oauth::consent,
    service::Service,
    state::{AppState, Core},
};

/// The framework's endpoints, behind the CSRF guard. The service's own
/// `/api` routes are merged next to these.
pub(crate) fn router<S: Service>(state: &AppState<S>) -> Router<AppState<S>> {
    let router = Router::new()
        .route("/me", get(me::<S>))
        .route("/meta", get(meta))
        .route("/tools", get(tools::list::<S>))
        .route("/tool-calls", get(tool_calls::list))
        .route("/tool-calls/{id}", get(tool_calls::show::<S>))
        .route("/tool-calls/{id}/approve", post(tool_calls::approve::<S>))
        .route("/tool-calls/{id}/discard", post(tool_calls::discard::<S>))
        .route("/sessions", get(sessions::list::<S>))
        .route(
            "/sessions/{id}",
            get(sessions::show::<S>)
                .patch(sessions::update::<S>)
                .delete(sessions::revoke),
        )
        .route(
            "/oauth/requests/{id}",
            get(consent::show).post(consent::decide),
        );
    #[cfg(feature = "push")]
    let router = router
        .route("/push/key", get(push::key))
        .route(
            "/push/subscriptions",
            post(push::subscribe).delete(push::unsubscribe),
        )
        .route("/push/test", post(push::test));
    router.layer(middleware::from_fn_with_state(
        state.core.clone(),
        csrf_guard,
    ))
}

/// Answers unknown `/api` paths, after the service's routes had their turn.
pub(crate) async fn not_found() -> AppError {
    AppError::NotFound
}

async fn me<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
) -> AppResult<Json<Value>> {
    let link = state.service.link_status(&state.core, user.id).await?;
    Ok(Json(json!({ "user": user, "link": link })))
}

/// What the dashboard needs to know about this server before signing in.
async fn meta(State(core): State<Core>) -> Json<Value> {
    let info = core.info;
    Json(json!({
        "backbone_version": env!("CARGO_PKG_VERSION"),
        "service": {
            "slug": info.slug,
            "name": info.name,
            "version": info.version,
            "icon": info.icon,
        },
        "features": core.features,
        "mcp_url": core.config.mcp_resource(),
    }))
}
