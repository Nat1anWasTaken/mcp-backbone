use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    auth::CurrentUser,
    error::{AppError, AppResult},
    mcp::{Source, Tool, session_action},
    service::Service,
    sessions::{self, AgentSession, SessionPatch, ToolAction, ToolPolicy},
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
    let registry = state.tools();
    if let Some(Some(tools)) = &patch.allowed_tools
        && let Some(unknown) = tools
            .iter()
            .find(|name| registry.find(name).is_none_or(Tool::is_builtin))
    {
        return Err(AppError::BadRequest(format!("unknown tool {unknown:?}")));
    }
    let policy = patch.tool_policy.as_ref().and_then(Option::as_ref);
    if !state.features.outbox
        && (patch.use_outbox == Some(true) || policy.is_some_and(ToolPolicy::uses_outbox))
    {
        return Err(AppError::BadRequest("this server has no outbox".to_owned()));
    }
    // Tools a policy names need not be served right now: tools defined by
    // data come and go, and the user's choice for one should outlast that.
    // Built-in tools are not the user's to configure.
    if let Some(builtin) = policy
        .into_iter()
        .flat_map(|policy| policy.tools.keys())
        .find(|name| registry.find(name).is_some_and(Tool::is_builtin))
    {
        return Err(AppError::BadRequest(format!(
            "{builtin:?} is a built-in tool"
        )));
    }
    if !sessions::update(&state.db, user.id, id, &patch).await? {
        return Err(AppError::NotFound);
    }
    let session = sessions::find(&state.db, user.id, id).await?;
    session.map(Json).ok_or(AppError::NotFound)
}

/// One of the service's tools, and what a session's permissions do with
/// its calls.
#[derive(Debug, Serialize)]
pub struct SessionTool {
    pub name: String,
    pub action: ToolAction,
    /// Where `action` comes from.
    pub source: Source,
    /// Calls go to the outbox, but the server has none, so they are denied.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub outbox_unavailable: bool,
}

/// `GET /api/sessions/{id}/tools`: what the session's permissions do with
/// each of the service's tools, before the service has its say on a call.
pub async fn tools<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<SessionTool>>> {
    let session = sessions::permissions::<S::Scope>(&state.db, user.id, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let registry = state.tools();
    let tools = registry
        .configurable()
        .map(|tool| {
            let (action, source) = match session_action(&session, tool) {
                // Legacy sessions' use_outbox only applies with an outbox.
                (ToolAction::Outbox, Source::Legacy) if !state.features.outbox => {
                    (ToolAction::Allow, Source::Legacy)
                }
                effective => effective,
            };
            SessionTool {
                name: tool.name.to_string(),
                action,
                source,
                outbox_unavailable: action == ToolAction::Outbox && !state.features.outbox,
            }
        })
        .collect();
    Ok(Json(tools))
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
