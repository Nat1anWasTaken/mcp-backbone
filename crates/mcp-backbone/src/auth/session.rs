use axum::{
    extract::{FromRef, FromRequestParts, OptionalFromRequestParts, State},
    http::{StatusCode, request::Parts},
};
use axum_extra::extract::{CookieJar, cookie::Cookie};
use chrono::{TimeDelta, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    config::user_allowed_sql,
    crypto::{hash_token, random_token},
    error::AppError,
    state::Core,
};

const TTL_DAYS: i64 = 30;

/// The signed-in dashboard user. Rejects with `401` when the session cookie
/// is missing or expired, or the user was removed from the allowlist since
/// signing in; use `Option<CurrentUser>` to make it optional.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct CurrentUser {
    pub id: Uuid,
    pub subject: String,
    pub login: Option<String>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub profile: Value,
}

impl<S> OptionalFromRequestParts<S> for CurrentUser
where
    Core: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Option<Self>, AppError> {
        let core = Core::from_ref(state);
        let name = core.info.cookie_name("session");
        let Some(cookie) = CookieJar::from_headers(&parts.headers).get(&name).cloned() else {
            return Ok(None);
        };
        let user = sqlx::query_as(concat!(
            "SELECT u.id, u.subject, u.login, u.name, u.email, u.avatar_url, u.profile
             FROM dashboard_sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = $1 AND s.expires_at > now() AND ",
            user_allowed_sql!(),
        ))
        .bind(hash_token(cookie.value()))
        .bind(&core.config.allowed_users)
        .fetch_optional(&core.db)
        .await?;
        Ok(user)
    }
}

impl<S> FromRequestParts<S> for CurrentUser
where
    Core: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        <Self as OptionalFromRequestParts<S>>::from_request_parts(parts, state)
            .await?
            .ok_or(AppError::Unauthorized)
    }
}

/// Creates a dashboard session for `user_id` and returns its cookie.
pub async fn start(core: &Core, user_id: Uuid) -> sqlx::Result<Cookie<'static>> {
    let token = random_token();
    sqlx::query(
        "INSERT INTO dashboard_sessions (token_hash, user_id, expires_at) VALUES ($1, $2, $3)",
    )
    .bind(hash_token(&token))
    .bind(user_id)
    .bind(Utc::now() + TimeDelta::days(TTL_DAYS))
    .execute(&core.db)
    .await?;
    Ok(super::cookie(
        &core.config,
        core.info.cookie_name("session"),
        token,
        "/",
        time::Duration::days(TTL_DAYS),
    ))
}

pub async fn logout(
    State(core): State<Core>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), AppError> {
    let name = core.info.cookie_name("session");
    if let Some(cookie) = jar.get(&name) {
        sqlx::query("DELETE FROM dashboard_sessions WHERE token_hash = $1")
            .bind(hash_token(cookie.value()))
            .execute(&core.db)
            .await?;
    }
    Ok((
        jar.remove(Cookie::build(name).path("/")),
        StatusCode::NO_CONTENT,
    ))
}
