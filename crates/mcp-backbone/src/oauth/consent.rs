//! The dashboard half of authorization: the consent page reads a pending
//! request and posts the user's decision, which yields the client redirect.

use anyhow::Context;
use axum::{
    Json,
    extract::{Path, State},
};
use chrono::{TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::redirect_uri;
use crate::{
    auth::CurrentUser,
    crypto::{hash_token, random_token},
    error::{AppError, AppResult},
    sessions::{self, ToolPolicy},
    state::Core,
};

const CODE_TTL: TimeDelta = TimeDelta::minutes(5);

#[derive(Serialize, FromRow)]
pub struct PendingRequest {
    pub(crate) client_id: String,
    pub(crate) client_name: Option<String>,
    pub(crate) client_uri: Option<String>,
    pub(crate) logo_uri: Option<String>,
    #[sqlx(skip)]
    pub(crate) origin: Option<String>,
    pub(crate) redirect_uri: String,
    pub(crate) scope: String,
    /// The user's active session for this client, when re-authorizing, so the
    /// consent form starts from its current settings instead of the defaults.
    #[sqlx(json(nullable))]
    pub(crate) existing_session: Option<ExistingSession>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ExistingSession {
    pub(crate) name: String,
    pub(crate) read_only: bool,
    pub(crate) use_outbox: bool,
}

pub async fn show(
    State(state): State<Core>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<PendingRequest>> {
    let mut request: PendingRequest = sqlx::query_as(
        "SELECT c.client_id, c.client_name, c.client_uri, c.logo_uri, r.redirect_uri, r.scope,
                to_jsonb(s) AS existing_session
         FROM oauth_requests r
         JOIN oauth_clients c ON c.client_id = r.client_id
         LEFT JOIN LATERAL (
             SELECT name, read_only, use_outbox FROM agent_sessions
             WHERE user_id = $2 AND client_id = r.client_id AND revoked_at IS NULL
         ) s ON true
         WHERE r.id = $1 AND r.expires_at > now()",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound)?;
    request.origin = redirect_uri::origin(&request.redirect_uri);
    Ok(Json(request))
}

/// The user's answer. On approval the optional fields override the defaults
/// of a new session, or the settings of the session being re-authorized.
#[derive(Deserialize)]
pub struct Decision {
    approve: bool,
    name: Option<String>,
    read_only: Option<bool>,
    /// Ignored unless the service enabled the outbox.
    use_outbox: Option<bool>,
}

#[derive(FromRow)]
struct ConsentedRequest {
    client_id: String,
    client_name: Option<String>,
    redirect_uri: String,
    state: Option<String>,
    scope: String,
    resource: Option<String>,
    code_challenge: String,
}

pub async fn decide(
    State(state): State<Core>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(decision): Json<Decision>,
) -> AppResult<Json<Value>> {
    let name = decision
        .name
        .as_deref()
        .map(sessions::normalize_name)
        .transpose()?;

    let mut tx = state.db.begin().await?;
    let request: ConsentedRequest = sqlx::query_as(
        "DELETE FROM oauth_requests r USING oauth_clients c
         WHERE r.id = $1 AND r.expires_at > now() AND c.client_id = r.client_id
         RETURNING r.client_id, c.client_name, r.redirect_uri, r.state, r.scope, r.resource,
                   r.code_challenge",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;

    let outcome = if decision.approve {
        let use_outbox = decision.use_outbox.filter(|_| state.features.outbox);
        let tool_policy = state
            .default_tool_policy
            .as_deref()
            .cloned()
            .map(|policy| policy.with_outbox_choice(use_outbox));
        let session_id = upsert_session(
            &mut tx,
            user.id,
            &request,
            name,
            decision.read_only,
            use_outbox,
            tool_policy,
        )
        .await?;
        ("code", issue_code(&mut tx, session_id, &request).await?)
    } else {
        ("error", "access_denied".to_owned())
    };
    let params = [outcome, ("iss", state.config.public_url.clone())]
        .into_iter()
        .chain(request.state.map(|s| ("state", s)));
    let redirect_to = redirect_uri::with_params(&request.redirect_uri, params)
        .context("building authorization response")?;
    tx.commit().await?;
    Ok(Json(json!({ "redirect_to": redirect_to })))
}

/// Re-authorizing a client reuses the user's active session for it, with
/// the tool policy it has.
async fn upsert_session(
    tx: &mut PgConnection,
    user_id: Uuid,
    request: &ConsentedRequest,
    name: Option<String>,
    read_only: Option<bool>,
    use_outbox: Option<bool>,
    tool_policy: Option<ToolPolicy>,
) -> sqlx::Result<Uuid> {
    let origin = redirect_uri::origin(&request.redirect_uri);
    let default_name = request
        .client_name
        .clone()
        .or_else(|| origin.clone())
        .unwrap_or_else(|| request.client_id.clone());
    sqlx::query_scalar(
        "INSERT INTO agent_sessions (user_id, client_id, name, origin, read_only, use_outbox,
                                     tool_policy)
         VALUES ($1, $2, COALESCE($3, $4), $5, COALESCE($6, false), COALESCE($7, false), $8)
         ON CONFLICT (user_id, client_id) WHERE revoked_at IS NULL DO UPDATE SET
             name = COALESCE($3, agent_sessions.name),
             origin = EXCLUDED.origin,
             read_only = COALESCE($6, agent_sessions.read_only),
             use_outbox = COALESCE($7, agent_sessions.use_outbox)
         RETURNING id",
    )
    .bind(user_id)
    .bind(&request.client_id)
    .bind(name)
    .bind(default_name)
    .bind(origin)
    .bind(read_only)
    .bind(use_outbox)
    .bind(tool_policy.map(sqlx::types::Json))
    .fetch_one(tx)
    .await
}

async fn issue_code(
    tx: &mut PgConnection,
    session_id: Uuid,
    request: &ConsentedRequest,
) -> sqlx::Result<String> {
    let code = random_token();
    sqlx::query(
        "INSERT INTO oauth_codes (code_hash, client_id, agent_session_id, redirect_uri,
             code_challenge, scope, resource, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(hash_token(&code))
    .bind(&request.client_id)
    .bind(session_id)
    .bind(&request.redirect_uri)
    .bind(&request.code_challenge)
    .bind(&request.scope)
    .bind(&request.resource)
    .bind(Utc::now() + CODE_TTL)
    .execute(tx)
    .await?;
    Ok(code)
}
