//! Web Push subscriptions of the dashboard PWA.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    auth::CurrentUser,
    error::{AppError, AppResult},
    push::{self, Notification, Subscription},
    state::Core,
};

pub async fn key(State(state): State<Core>, _: CurrentUser) -> AppResult<Json<Value>> {
    let push = state.push.as_ref().ok_or(AppError::NotFound)?;
    Ok(Json(json!({ "public_key": push.public_key() })))
}

pub async fn subscribe(
    State(state): State<Core>,
    user: CurrentUser,
    headers: HeaderMap,
    Json(subscription): Json<Subscription>,
) -> AppResult<StatusCode> {
    subscription.validate().map_err(AppError::BadRequest)?;
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    push::subscribe(&state.db, user.id, &subscription, user_agent).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Unsubscribe {
    endpoint: String,
}

pub async fn unsubscribe(
    State(state): State<Core>,
    user: CurrentUser,
    Json(body): Json<Unsubscribe>,
) -> AppResult<StatusCode> {
    push::unsubscribe(&state.db, user.id, &body.endpoint).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends a test notification to the user's devices; returns how many got it.
pub async fn test(State(state): State<Core>, user: CurrentUser) -> AppResult<Json<Value>> {
    let notification = Notification {
        tag: "test".into(),
        title: format!("{} MCP", state.info.name),
        body: "Notifications work. You'll be notified when an agent puts an action in your outbox."
            .into(),
        url: "/outbox".into(),
        expires_at: None,
    };
    let delivered = push::notify_user(&state, user.id, &notification).await?;
    Ok(Json(json!({ "delivered": delivered })))
}
