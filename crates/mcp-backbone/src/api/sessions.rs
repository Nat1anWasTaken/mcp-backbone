use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use uuid::Uuid;

use crate::{
    auth::CurrentUser,
    error::{AppError, AppResult},
    service::Service,
    sessions::{self, AgentSession, SessionPatch},
    state::{AppState, Core},
};

type Session<S> = AgentSession<<S as Service>::Scope>;

pub async fn list<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
) -> AppResult<Json<Vec<Session<S>>>> {
    Ok(Json(sessions::list_active(&state.db, user.id).await?))
}

pub async fn show<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Session<S>>> {
    let session = sessions::find(&state.db, user.id, id).await?;
    session.map(Json).ok_or(AppError::NotFound)
}

pub async fn update<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(mut patch): Json<SessionPatch<S::Scope>>,
) -> AppResult<Json<Session<S>>> {
    patch.validate()?;
    if let Some(Some(tools)) = &patch.allowed_tools
        && let Some(unknown) = tools
            .iter()
            .find(|name| !state.registry.configurable().any(|tool| tool.name == *name))
    {
        return Err(AppError::BadRequest(format!("unknown tool {unknown:?}")));
    }
    if !state.features.outbox && patch.use_outbox == Some(true) {
        return Err(AppError::BadRequest("this server has no outbox".to_owned()));
    }
    if !sessions::update(&state.db, user.id, id, &patch).await? {
        return Err(AppError::NotFound);
    }
    let session = sessions::find(&state.db, user.id, id).await?;
    session.map(Json).ok_or(AppError::NotFound)
}

pub async fn revoke(
    State(core): State<Core>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if !sessions::revoke(&core.db, user.id, id).await? {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
