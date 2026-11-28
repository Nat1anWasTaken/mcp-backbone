//! The user's outbox: write tool calls that wait there for the user to
//! approve or discard them.
//!
//! A call sent to the outbox is logged as `queued`, and its parsed request is
//! stored with it, encrypted, so it survives restarts. For the agent, queuing
//! is the call's normal result, not something to follow up: it gets a link
//! to the call's outbox page right away, and may check the outcome with
//! `check_outbox` if it needs it, or withdraw it with `discard_outbox` while
//! it is undecided. Approving admits and runs it under the session's current
//! permissions; discarding or expiry drops it, which the agent hears as a
//! decision rather than an error. Either way, the
//! outcome stays available to `check_outbox`: in full until the call's
//! outbox window closes, as logged after that. A sweep expires calls whose
//! window closed undecided and drops what is stored for them.
//!
//! The user hears about new calls through Web Push, and may edit a call's
//! arguments as they approve it; the agent is then told what actually ran.

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::http::StatusCode;

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgPool, types::Json};
use uuid::Uuid;

use super::{
    log::{self, NewCall, Status, ToolCall},
    output::{failure, render, success},
    pipeline::{self, Stop},
    tools::{Call, CheckOutbox, DiscardOutbox, MAX_DISCARDS, Tool},
};
use crate::{
    crypto::sealed,
    error::{AppError, AppResult},
    oauth::AgentPrincipal,
    service::{CallContext, Linked, Service},
    sessions::{self, Permissions},
    state::AppState,
};

const DISCARDED: &str = "This action was discarded from the user's outbox, by the user or by \
                         this connection with discard_outbox, so it did not run. That is a \
                         decision, not an error: do not retry it unless the user asks.";
const EXPIRED: &str = "This action expired in the user's outbox before they reviewed it, so it \
                       did not run. Do not retry it unless the user asks.";
/// How often calls are checked for a closed outbox window.
const SWEEP_INTERVAL: Duration = Duration::from_secs(10);

/// Runs [`sweep`] now and then every [`SWEEP_INTERVAL`], for the lifetime of
/// the process.
pub fn spawn_sweeper(db: PgPool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(SWEEP_INTERVAL);
        loop {
            interval.tick().await;
            if let Err(err) = sweep(&db).await {
                tracing::warn!(error = ?err, "sweeping the outbox");
            }
        }
    });
}

/// Expires the calls whose outbox window closed undecided, and drops what
/// is stored for every call whose window closed, except calls still running:
/// their outcome is stored once they end, and goes with the next sweep.
pub async fn sweep(db: &PgPool) -> sqlx::Result<()> {
    let expired = log::expire_lapsed(db).await?;
    if expired > 0 {
        tracing::debug!(expired, "expired calls in the outbox");
    }
    sqlx::query(
        "DELETE FROM outbox_requests o USING tool_calls t
         WHERE t.id = o.tool_call_id AND t.outbox_expires_at <= now()
           AND t.status <> 'running'",
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Stores `call` of `tool`, logged as `id`, until it is decided or its
/// outbox window closes, with the tool as the dashboard describes it.
async fn store<S: Service>(
    state: &AppState<S>,
    db: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    tool: &Tool<S>,
    call: &dyn Call<S>,
) -> sqlx::Result<()> {
    let arguments = serde_json::to_vec(&call.stored_arguments())
        .map_err(|err| sqlx::Error::Encode(err.into()))?;
    let request = sealed::seal(&state.config.encryption_key, id.as_bytes(), &arguments)
        .map_err(|err| sqlx::Error::Encode(err.into()))?;
    let snapshot = serde_json::to_value(tool).map_err(|err| sqlx::Error::Encode(err.into()))?;
    sqlx::query("INSERT INTO outbox_requests (tool_call_id, request, tool) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(request)
        .bind(snapshot)
        .execute(db)
        .await?;
    Ok(())
}

/// A stored request, parsed again with the tool as it is now.
pub(crate) struct Restored<S: Service> {
    pub call: Box<dyn Call<S>>,
    pub tool: Arc<Tool<S>>,
    /// Whether the tool's definition changed since the call was queued.
    pub changed: bool,
}

/// Why a stored request cannot run.
#[derive(Debug)]
pub(crate) enum Unrestorable {
    /// Its tool is no longer served.
    Removed(String),
    /// It is no longer stored, cannot be read, or no longer parses.
    Unreadable(String),
}

impl Unrestorable {
    fn message(self) -> String {
        match self {
            Self::Removed(message) | Self::Unreadable(message) => message,
        }
    }
}

/// The stored request of the user's call `id`, parsed again with its tool
/// as it is now, or why it cannot be had.
async fn restore<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    id: Uuid,
) -> sqlx::Result<Result<Restored<S>, Unrestorable>> {
    let stored: Option<(String, Option<String>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT t.tool, t.tool_hash, o.request FROM outbox_requests o
         JOIN tool_calls t ON t.id = o.tool_call_id
         WHERE o.tool_call_id = $1 AND t.user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((name, hash, Some(request))) = stored else {
        return Ok(Err(Unrestorable::Unreadable(
            "the request is no longer stored".into(),
        )));
    };
    let Some(tool) = state
        .tools()
        .get(&name)
        .filter(|tool| !tool.is_builtin())
        .cloned()
    else {
        return Ok(Err(Unrestorable::Removed(format!(
            "{name} no longer exists"
        ))));
    };
    let arguments = sealed::open(&state.config.encryption_key, id.as_bytes(), &request)
        .and_then(|json| Ok(serde_json::from_slice::<Value>(&json)?));
    let arguments = match arguments {
        Ok(arguments) => arguments,
        Err(err) => {
            tracing::error!(%id, error = ?err, "reading a stored request");
            return Ok(Err(Unrestorable::Unreadable(
                "the stored request could not be read".into(),
            )));
        }
    };
    let changed = hash.is_some_and(|hash| hash != tool.hash);
    Ok(match tool.parse(&arguments).expect("a service tool") {
        Ok(call) => Ok(Restored {
            call,
            tool,
            changed,
        }),
        Err(err) => Err(Unrestorable::Unreadable(format!(
            "the stored request no longer parses: {err}"
        ))),
    })
}

/// The full arguments of a call still in the outbox, which the log may have
/// truncated.
pub async fn arguments<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    id: Uuid,
) -> sqlx::Result<Option<Value>> {
    Ok(restore(state, user_id, id)
        .await?
        .ok()
        .map(|restored| restored.call.log_arguments()))
}

/// The tool of a call still in the outbox as the dashboard described it
/// when the call was queued.
pub async fn snapshot(db: &PgPool, id: Uuid) -> sqlx::Result<Option<Value>> {
    Ok(sqlx::query_scalar::<_, Option<Value>>(
        "SELECT tool FROM outbox_requests WHERE tool_call_id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .flatten())
}

/// Keeps the full outcome of an approved call for `check_outbox` until the
/// call's outbox window closes.
async fn settle(db: &PgPool, id: Uuid, outcome: &CallToolResult) -> sqlx::Result<()> {
    sqlx::query("UPDATE outbox_requests SET outcome = $2 WHERE tool_call_id = $1")
        .bind(id)
        .bind(Json(outcome))
        .execute(db)
        .await?;
    Ok(())
}

/// The full outcome kept by [`settle`], while it is kept.
async fn stored_outcome(db: &PgPool, id: Uuid) -> sqlx::Result<Option<CallToolResult>> {
    let outcome: Option<Json<CallToolResult>> = sqlx::query_scalar(
        "SELECT outcome FROM outbox_requests WHERE tool_call_id = $1 AND outcome IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(outcome.map(|Json(outcome)| outcome))
}

/// Queues `call` in the user's outbox for `ttl` and notifies them. Returns at
/// once with where the user can review it, so the agent can share the link
/// and carry on.
pub async fn request<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    tool: &Tool<S>,
    entry: &NewCall,
    call: Box<dyn Call<S>>,
    ttl: TimeDelta,
) -> sqlx::Result<CallToolResult> {
    let id = Uuid::new_v4();
    let expires_at = Utc::now() + ttl;
    let mut tx = state.db.begin().await?;
    log::start_queued(&mut *tx, id, entry, expires_at).await?;
    store(state, &mut *tx, id, tool, call.as_ref()).await?;
    tx.commit().await?;
    // Detached and best-effort: notifying must not hold up or fail the call.
    #[cfg(feature = "push")]
    if state.features.push {
        tokio::spawn(notify(
            state.clone(),
            principal,
            tool.title.to_string(),
            id,
            call.summary(),
            expires_at,
        ));
    }
    #[cfg(not(feature = "push"))]
    let _ = (tool, principal);
    Ok(queued(state, id, Some(expires_at)))
}

/// Tells the user's devices that call `id` landed in their outbox.
#[cfg(feature = "push")]
async fn notify<S: Service>(
    state: AppState<S>,
    principal: AgentPrincipal,
    title: String,
    id: Uuid,
    summary: Option<String>,
    expires_at: DateTime<Utc>,
) {
    let session: Option<String> =
        sqlx::query_scalar("SELECT name FROM agent_sessions WHERE id = $1")
            .bind(principal.session_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let notification = crate::push::Notification {
        tag: id.simple().to_string(),
        title: format!("Outbox: {title}"),
        body: notification_body(session.as_deref(), summary.as_deref()),
        url: format!("/outbox/{id}"),
        expires_at: Some(expires_at),
    };
    if let Err(err) = crate::push::notify_user(&state, principal.user_id, &notification).await {
        tracing::warn!(%id, error = ?err, "notifying about a call in the outbox");
    }
}

/// One line on who queued what, e.g. `Claude → @alice: Hi there`.
#[cfg(feature = "push")]
fn notification_body(session: Option<&str>, summary: Option<&str>) -> String {
    let who = session.unwrap_or("An agent");
    match summary {
        Some(line) if line.starts_with('→') => format!("{who} {line}"),
        Some(line) => format!("{who}: {line}"),
        None => format!("{who} queued an action."),
    }
}

/// The `check_outbox` tool: what became of a call queued in the outbox, or
/// that it is still there. Never waits.
pub async fn check_outbox<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    args: &Value,
) -> sqlx::Result<CallToolResult> {
    let id = match CheckOutbox::deserialize(args) {
        Ok(args) => args.tool_call_id,
        Err(err) => return Ok(failure(format!("Invalid arguments: {err}"))),
    };
    let call = match log::find(&state.db, principal.user_id, id).await? {
        Some(call) if call.session_id == principal.session_id => call,
        _ => {
            return Ok(failure(format!(
                "This connection has no action with tool_call_id {id}."
            )));
        }
    };
    // The full outcome while it is kept, otherwise the log's.
    if let Some(outcome) = stored_outcome(&state.db, id).await? {
        return Ok(outcome);
    }
    Ok(outcome(&call).unwrap_or_else(|| queued(state, id, call.outbox_expires_at)))
}

/// The `discard_outbox` tool: withdraws the session's own calls still
/// undecided in the outbox, and says what became of the others.
pub async fn discard_own<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    args: &Value,
) -> sqlx::Result<CallToolResult> {
    let mut ids = match DiscardOutbox::deserialize(args) {
        Ok(args) => args.tool_call_ids,
        Err(err) => return Ok(failure(format!("Invalid arguments: {err}"))),
    };
    if ids.is_empty() || ids.len() > MAX_DISCARDS {
        return Ok(failure(format!(
            "Invalid arguments: tool_call_ids must hold 1 to {MAX_DISCARDS} IDs."
        )));
    }
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));

    let discarded =
        log::discard_queued(&state.db, principal.user_id, principal.session_id, &ids).await?;
    // The log tells the outcome; nothing stored is needed any more.
    sqlx::query("DELETE FROM outbox_requests WHERE tool_call_id = ANY($1)")
        .bind(&discarded)
        .execute(&state.db)
        .await?;

    let mut lines = Vec::with_capacity(ids.len());
    let mut results = Vec::with_capacity(ids.len());
    for id in ids {
        let (status, line) = if discarded.contains(&id) {
            (
                json!(Status::Discarded),
                "discarded, so it will not run.".to_owned(),
            )
        } else {
            match log::find(&state.db, principal.user_id, id).await? {
                Some(call) if call.session_id == principal.session_id => {
                    // Still queued here means its window just closed.
                    let status = match call.status {
                        Status::Queued => Status::Expired,
                        status => status,
                    };
                    (json!(status), already_decided(status))
                }
                _ => (
                    json!("not_found"),
                    "this connection has no action with this ID.".to_owned(),
                ),
            }
        };
        lines.push(format!("{id}: {line}"));
        results.push(json!({ "tool_call_id": id, "status": status }));
    }
    let mut result = success(lines.join("\n"));
    result.structured_content = Some(json!({ "results": results }));
    Ok(result)
}

/// Why a call that already left the outbox with `status` was not discarded.
fn already_decided(status: Status) -> String {
    let what = match status {
        Status::Running => "the user approved it and it is running",
        Status::Ok => "the user approved it and it ran",
        Status::Error => "the user approved it, but it failed",
        Status::Denied => "the user approved it, but the connection's permissions refused it",
        Status::Discarded => "it was already discarded",
        Status::Queued | Status::Expired => "it expired before the user decided",
    };
    format!("not discarded: {what}. check_outbox gives its outcome.")
}

/// What a logged call tells the agent; `None` while it is undecided or running.
fn outcome(call: &ToolCall) -> Option<CallToolResult> {
    let lapsed = call
        .outbox_expires_at
        .is_some_and(|expires_at| expires_at <= Utc::now());
    let mut outcome = match call.status {
        Status::Queued if lapsed => not_run(EXPIRED),
        Status::Queued | Status::Running => return None,
        Status::Ok => success(render(call.result.as_ref())),
        Status::Error | Status::Denied => failure(call.error.clone().unwrap_or_default()),
        Status::Discarded => not_run(DISCARDED),
        Status::Expired => not_run(EXPIRED),
    };
    if call.original_arguments.is_some() {
        note_edit(&mut outcome, &call.arguments);
    }
    Some(outcome)
}

/// A call that left the outbox without running. The user chose that, so the
/// agent hears it as an answer rather than an error.
fn not_run(message: &str) -> CallToolResult {
    success(message.to_owned())
}

/// Tells the agent the user changed its request, so it does not assume its
/// own arguments were used.
fn note_edit(outcome: &mut CallToolResult, arguments: &Value) {
    let note = format!(
        "The user edited this request in their outbox before approving it. It ran with these \
         arguments: {arguments}"
    );
    outcome.content.insert(0, ContentBlock::text(note));
}

/// Tells the agent a call is queued in the user's outbox, which needs nothing
/// more from it, and where the user can review it.
fn queued(
    state: &crate::state::Core,
    id: Uuid,
    expires_at: Option<DateTime<Utc>>,
) -> CallToolResult {
    let url = format!("{}/outbox/{id}", state.config.public_url);
    let expires_at = expires_at.map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true));
    let until = expires_at
        .as_ref()
        .map(|at| format!(" It stays there until {at}."))
        .unwrap_or_default();
    let mut result = CallToolResult::success(vec![ContentBlock::text(format!(
        "Queued in the user's outbox. This connection's write actions go through the user: \
         they review this one, may edit it, and approve or discard it themselves.{until} \
         This is the expected result, not an error, and needs no follow-up from you. Tell \
         the user it is in their outbox at {url} and carry on.\n\
         It has not run yet, so do not assume it did. Only if you later need its result (for \
         example once the user says they handled it), call check_outbox with \
         {{\"tool_call_id\": \"{id}\"}}; do not poll it. If you no longer want it to run, \
         withdraw it with discard_outbox while the user has not decided it."
    ))]);
    result.structured_content = Some(json!({
        "status": "queued",
        "tool_call_id": id,
        "outbox_url": url,
        "expires_at": expires_at,
    }));
    result
}

/// Runs a call the user approved in the dashboard, with `patch` merged over
/// its arguments if they edited it, provided the session still permits it;
/// otherwise the call ends with the reason and this fails with it.
///
/// A call whose tool changed since it was queued (see [`Tool::hash`]) is
/// only approved when `acknowledge_changes` is set, after the user reviewed
/// it against the tool as it is now: otherwise this fails with
/// `409 tool_changed` and the call stays in the outbox. One whose tool is no
/// longer served fails with `409 tool_removed`; it can only be discarded.
pub async fn approve<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    id: Uuid,
    patch: Option<&JsonObject>,
    acknowledge_changes: bool,
) -> AppResult<ToolCall> {
    let restored = match restore(state, user_id, id).await? {
        Err(Unrestorable::Removed(message)) => {
            // Unless the call is not the user's or already left the outbox.
            log::find(&state.db, user_id, id)
                .await?
                .filter(|call| call.status == Status::Queued)
                .ok_or(AppError::NotFound)?;
            return Err(AppError::coded(
                StatusCode::CONFLICT,
                "tool_removed",
                message,
            ));
        }
        Ok(restored) if restored.changed && !acknowledge_changes => {
            return Err(AppError::coded(
                StatusCode::CONFLICT,
                "tool_changed",
                format!(
                    "{} changed since this call was queued. Review the call against the tool \
                     as it is now, then approve it again.",
                    restored.tool.name
                ),
            ));
        }
        restored => restored.map_err(Unrestorable::message),
    };
    let (request, arguments) = match patch.filter(|patch| !patch.is_empty()) {
        None => (restored, None),
        Some(patch) => {
            let Ok(restored) = restored else {
                return Err(undecidable(state, user_id, id).await);
            };
            let edited = restored
                .call
                .edited(patch)
                .map_err(|err| AppError::BadRequest(format!("Invalid edit: {err}")))?;
            let arguments = edited.log_arguments();
            let restored = Restored {
                call: edited,
                ..restored
            };
            (Ok(restored), Some(arguments))
        }
    };
    let Some(call) =
        log::decide(&state.db, user_id, id, Status::Running, arguments.as_ref()).await?
    else {
        return Err(undecidable(state, user_id, id).await);
    };
    // Only this request won the decision, so the call must now run. The
    // stored request is no longer needed (best-effort: the sweep drops it
    // anyway), but its row stays for the outcome. The call is logged with
    // the tool it runs as.
    let hash = request
        .as_ref()
        .ok()
        .map(|restored| restored.tool.hash.clone());
    if let Err(err) = sqlx::query(
        "WITH dropped AS (UPDATE outbox_requests SET request = NULL WHERE tool_call_id = $1)
         UPDATE tool_calls SET tool_hash = COALESCE($2, tool_hash) WHERE id = $1",
    )
    .bind(id)
    .bind(hash)
    .execute(&state.db)
    .await
    {
        tracing::warn!(%id, error = ?err, "dropping an approved call's stored request");
    }
    // Detached, so the call ends logged and settled even if the dashboard
    // request goes away.
    let state = state.clone();
    tokio::spawn(async move { run_approved(&state, user_id, call, request).await })
        .await
        .map_err(|err| AppError::Internal(err.into()))?
}

async fn run_approved<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    call: ToolCall,
    request: Result<Restored<S>, String>,
) -> AppResult<ToolCall> {
    let started = Instant::now();
    let principal = AgentPrincipal {
        user_id,
        session_id: call.session_id,
    };
    let (mut outcome, logged, stopped) =
        match admit_approved(state, principal, &call, request).await {
            Ok((linked, restored, session)) => {
                let (outcome, logged) = pipeline::execute(
                    state,
                    user_id,
                    restored.tool,
                    linked,
                    restored.call,
                    session,
                    call.id,
                    started,
                )
                .await;
                (outcome, logged, None)
            }
            Err(stop) => {
                let message = stop.message.clone();
                let (outcome, logged) = pipeline::abort(state, call.id, stop, started).await;
                (outcome, logged, Some(message))
            }
        };
    if call.original_arguments.is_some() {
        note_edit(&mut outcome, &call.arguments);
    }
    if let Err(err) = settle(&state.db, call.id, &outcome).await {
        // check_outbox falls back to the log's bounded result.
        tracing::warn!(id = %call.id, error = ?err, "storing the outcome of an approved call");
    }
    let logged = logged?;
    match stopped {
        Some(message) => Err(AppError::Conflict(message)),
        None => Ok(logged),
    }
}

/// The approved request, admitted under the session's current permissions.
#[allow(clippy::type_complexity)]
async fn admit_approved<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    call: &ToolCall,
    request: Result<Restored<S>, String>,
) -> Result<(Linked<S::Account>, Restored<S>, Permissions<S::Scope>), Stop> {
    let restored = request.map_err(Stop::error)?;
    let session = sessions::permissions(&state.db, principal.user_id, principal.session_id)
        .await
        .map_err(|err| {
            tracing::error!(id = %call.id, error = ?err, "loading permissions to approve a call");
            Stop::error("the connection's permissions could not be read")
        })?
        .ok_or_else(|| Stop::error(pipeline::REVOKED))?;
    let cx = CallContext {
        user_id: principal.user_id,
        session_id: principal.session_id,
        permissions: &session,
        tool: &restored.tool,
        approving: true,
    };
    // Approving it is what the outbox asked for.
    let (_, linked) = pipeline::admit(state, &cx, restored.call.as_ref()).await?;
    Ok((linked, restored, session))
}

pub async fn discard<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    id: Uuid,
) -> AppResult<ToolCall> {
    let Some(call) = log::decide(&state.db, user_id, id, Status::Discarded, None).await? else {
        return Err(undecidable(state, user_id, id).await);
    };
    // The log tells the outcome; nothing stored is needed any more.
    sqlx::query("DELETE FROM outbox_requests WHERE tool_call_id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(call)
}

/// Why the user's call `id` could not be decided.
async fn undecidable<S: Service>(state: &AppState<S>, user_id: Uuid, id: Uuid) -> AppError {
    match log::find(&state.db, user_id, id).await {
        Ok(Some(_)) => AppError::Conflict("this call is no longer in the outbox".into()),
        Ok(None) => AppError::NotFound,
        Err(err) => err.into(),
    }
}

/// Whether anything is stored for call `id`.
#[cfg(test)]
pub async fn holds<S: Service>(state: &AppState<S>, id: Uuid) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM outbox_requests WHERE tool_call_id = $1)")
        .bind(id)
        .fetch_one(&state.db)
        .await
        .unwrap()
}
