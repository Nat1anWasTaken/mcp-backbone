use axum::{Json, extract::State};
use serde_json::Value;

use crate::{auth::CurrentUser, error::AppResult, service::Service, state::AppState};

/// The service's tools, which sessions may be allowed or not.
pub async fn list<S: Service>(
    State(state): State<AppState<S>>,
    _: CurrentUser,
) -> AppResult<Json<Vec<Value>>> {
    let tools = state
        .registry
        .configurable()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()
        .map_err(anyhow::Error::from)?;
    Ok(Json(tools))
}
