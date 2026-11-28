//! `/api/links`: the user's links to their upstream accounts, for services
//! that link several per user.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};

use crate::{
    auth::CurrentUser,
    error::{AppError, AppResult},
    links::{KeyedLinkStatus, LinkStore},
    service::Service,
    state::{AppState, Core},
};

/// `GET /api/links`: every link of the user's, by key.
pub async fn list(
    State(core): State<Core>,
    user: CurrentUser,
) -> AppResult<Json<Vec<KeyedLinkStatus>>> {
    Ok(Json(LinkStore::new(&core).list(user.id).await?))
}

/// `DELETE /api/links/{key}`: disconnects the link `key` through
/// [`Service::unlink`].
pub async fn delete<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(key): Path<String>,
) -> AppResult<StatusCode> {
    match state.service.unlink(&state.core, user.id, &key).await? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(AppError::NotFound),
    }
}
