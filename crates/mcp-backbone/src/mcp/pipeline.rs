//! The path every tool call takes: permission checks, the outbox, execution and
//! the call log.

use std::time::Instant;

use rmcp::{
    ErrorData,
    model::{CallToolResult, JsonObject},
};
use serde_json::Value;
use uuid::Uuid;

use super::{
    log::{self, NewCall, Status, ToolCall},
    outbox,
    output::failure,
    policy::{self, Denial},
    tools::{Action, Call, Tool},
};
use crate::{
    oauth::AgentPrincipal,
    service::{Access, Failure, Linked, Refusal, Scope, Service},
    sessions::{self, Permissions},
    state::AppState,
    upstream,
};

pub const REVOKED: &str = "This connection was disconnected in the dashboard.";

/// Handles `tools/call`. Only an unknown tool, a revoked session or an
/// internal failure is a protocol error; everything else is a tool result the
/// agent can read.
pub async fn call<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    name: &str,
    args: JsonObject,
) -> Result<CallToolResult, ErrorData> {
    let tool = state
        .registry
        .find(name)
        .ok_or_else(|| ErrorData::invalid_params(format!("unknown tool: {name}"), None))?;
    let session = load_session(state, principal).await?;
    let args = Value::Object(args);
    let service_name = state.info.name;
    let result = match &tool.action {
        Action::Service(_) => run(state, principal, session, tool, args).await,
        Action::CheckOutbox => match policy::check_tool(&session, tool, service_name) {
            Ok(()) => outbox::check_outbox(state, principal, &args).await,
            Err(denial) => Ok(failure(denial.to_string())),
        },
        Action::DiscardOutbox => match policy::check_tool(&session, tool, service_name) {
            Ok(()) => outbox::discard_own(state, principal, &args).await,
            Err(denial) => Ok(failure(denial.to_string())),
        },
    };
    result.map_err(internal_error)
}

/// The session's permissions, read fresh on every request so dashboard
/// changes apply immediately.
pub async fn load_session<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
) -> Result<Permissions<S::Scope>, ErrorData> {
    sessions::permissions(&state.db, principal.user_id, principal.session_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| ErrorData::invalid_request(REVOKED, None))
}

fn internal_error(err: sqlx::Error) -> ErrorData {
    tracing::error!(error = ?err, "serving an MCP request");
    ErrorData::internal_error("internal error", None)
}

async fn run<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    session: Permissions<S::Scope>,
    tool: &Tool<S>,
    args: Value,
) -> sqlx::Result<CallToolResult> {
    let started = Instant::now();
    let parsed = state
        .registry
        .parse(tool, &args)
        .expect("run is only called for service tools");
    let request = match parsed {
        Ok(request) => request,
        Err(err) => {
            let entry = NewCall::unparsed(principal, tool.name, &args);
            let stop = Stop::error(format!("Invalid arguments: {err}"));
            return refuse(state, &entry, stop, started).await;
        }
    };
    drop(args);
    let entry = NewCall::new(principal, tool.name, &request.log_arguments());
    let linked = match admit(state, principal, &session, tool, request.as_ref()).await {
        Ok(linked) => linked,
        Err(stop) => return refuse(state, &entry, stop, started).await,
    };
    if policy::goes_to_outbox(state.features.outbox, &session, tool) {
        let ttl = session.outbox_ttl();
        return outbox::request(state, principal, tool, &entry, request, ttl).await;
    }
    // Detached: rmcp drops this request's future when the client goes away,
    // but an action that started must run to its end and be logged.
    let state = state.clone();
    let name = tool.name;
    let task = tokio::spawn(async move {
        let id = log::start(&state.db, &entry).await?;
        let (outcome, logged) = execute(
            &state,
            principal.user_id,
            name,
            linked,
            request,
            session,
            id,
            started,
        )
        .await;
        if let Err(err) = logged {
            // The agent still gets the outcome.
            tracing::error!(%id, error = ?err, "logging the outcome of a tool call");
        }
        Ok(outcome)
    });
    task.await.unwrap_or_else(|err| {
        tracing::error!(tool = name, error = ?err, "tool call task failed");
        Ok(failure("internal error"))
    })
}

/// Why a call ended without running, and how it is logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub status: Status,
    pub message: String,
}

impl Stop {
    /// The call failed; logged as `error`.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            status: Status::Error,
            message: message.into(),
        }
    }

    /// The session's permissions refuse the call; logged as `denied`.
    pub fn denied(message: impl Into<String>) -> Self {
        Self {
            status: Status::Denied,
            message: message.into(),
        }
    }
}

impl From<Denial> for Stop {
    fn from(denial: Denial) -> Self {
        Self::denied(denial.to_string())
    }
}

/// The checks every call passes before it runs, live or once the user
/// approved it. Returns the account to run it with: the scope is checked with
/// it, so what was checked is what is acted on.
pub(crate) async fn admit<S: Service>(
    state: &AppState<S>,
    principal: AgentPrincipal,
    session: &Permissions<S::Scope>,
    tool: &Tool<S>,
    request: &dyn Call<S>,
) -> Result<Linked<S::Account>, Stop> {
    policy::check_tool(session, tool, state.info.name)?;
    let service = &state.service;
    let user_id = principal.user_id;
    let linked = match service.account(&state.core, user_id).await {
        Ok(Access::Ready(linked)) => linked,
        Ok(Access::NotLinked) => return Err(Stop::error(service.not_linked_message(state))),
        Ok(Access::NeedsRelink) => return Err(Stop::error(service.relink_message(state))),
        Ok(Access::Unavailable(message)) => {
            tracing::warn!(%user_id, %message, "the account is unavailable");
            return Err(Stop::error(message));
        }
        Err(err) => {
            tracing::error!(error = ?err, "loading the user's account");
            return Err(Stop::error("internal error"));
        }
    };
    if !session.scope.is_restricted() {
        return Ok(linked);
    }
    let scope = &session.scope;
    let err = match service
        .check_target(&linked.account, scope, request.target())
        .await
    {
        Ok(()) => return Ok(linked),
        Err(Refusal::Stop(stop)) => return Err(stop),
        Err(Refusal::Upstream(err)) => err,
    };
    let stale = linked.token_hash.as_deref();
    if service.classify(&err) != Failure::Unauthorized || !service.can_refresh() {
        return Err(failed(state, user_id, stale, &err).await);
    }
    // The check was rejected with a stale credential: renew it once and
    // check again, so the call runs with what was checked.
    let Some(fresh) = renew(state, user_id, stale).await? else {
        return Err(failed(state, user_id, stale, &err).await);
    };
    match service
        .check_target(&fresh.account, scope, request.target())
        .await
    {
        Ok(()) => Ok(fresh),
        Err(Refusal::Stop(stop)) => Err(stop),
        Err(Refusal::Upstream(err)) => {
            Err(failed(state, user_id, fresh.token_hash.as_deref(), &err).await)
        }
    }
}

/// Renews the credential hashed `stale_hash` after the upstream service
/// rejected it: a fresh account, or `None` when the credential is gone.
/// Fails with a transient error, leaving the link as it is, when renewing
/// failed for now.
async fn renew<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    stale_hash: Option<&str>,
) -> Result<Option<Linked<S::Account>>, Stop> {
    state
        .service
        .refresh(state, user_id, stale_hash)
        .await
        .map_err(|err| {
            tracing::error!(%user_id, error = ?err, "renewing the credential");
            Stop::error(format!(
                "Couldn't renew the user's sign-in with {} just now; try again shortly.",
                state.info.name
            ))
        })
}

/// What an upstream failure tells the agent, flagging the link when the
/// upstream service rejected the credential.
async fn failed<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    token_hash: Option<&str>,
    err: &S::Error,
) -> Stop {
    match state.service.classify(err) {
        Failure::Unauthorized => {
            upstream::mark_rejected(state, user_id, token_hash).await;
            Stop::error(state.service.relink_message(state))
        }
        Failure::Denied(message) => Stop::denied(message),
        Failure::Other => Stop::error(err.to_string()),
    }
}

/// Logs a call that ends without running.
async fn refuse<S: Service>(
    state: &AppState<S>,
    entry: &NewCall,
    stop: Stop,
    started: Instant,
) -> sqlx::Result<CallToolResult> {
    log::record(
        &state.db,
        entry,
        stop.status,
        &stop.message,
        started.elapsed(),
    )
    .await?;
    Ok(failure(stop.message))
}

/// Runs an admitted call of the tool `name` that is logged as `running`
/// under `id`. When the upstream service rejects the credential and the
/// service can renew it, the call runs once more with the renewed one if the
/// tool is [retry-safe](Tool::retry_safe), and otherwise ends saying it was
/// not repeated. When renewing fails for now, the call ends with a
/// transient error and the link is left as it is.
/// Returns the tool result and the call as logged.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute<S: Service>(
    state: &AppState<S>,
    user_id: Uuid,
    name: &str,
    linked: Linked<S::Account>,
    request: Box<dyn Call<S>>,
    session: Permissions<S::Scope>,
    id: Uuid,
    started: Instant,
) -> (CallToolResult, sqlx::Result<ToolCall>) {
    let service = &state.service;
    let retry_safe = state.registry.find(name).is_some_and(Tool::retry_safe);
    let retry = (service.can_refresh() && retry_safe).then(|| request.stored_arguments());
    let scope = session.scope.0;
    let mut token_hash = linked.token_hash;
    let mut outcome = request.run(linked.account, scope.clone()).await;
    if let Err(err) = &outcome
        && service.classify(err) == Failure::Unauthorized
        && service.can_refresh()
    {
        let fresh = match renew(state, user_id, token_hash.as_deref()).await {
            Ok(fresh) => fresh,
            Err(stop) => return abort(state, id, stop, started).await,
        };
        match (fresh, retry) {
            (Some(fresh), Some(args)) => {
                let retried = state
                    .registry
                    .find(name)
                    .and_then(|tool| state.registry.parse(tool, &args));
                if let Some(Ok(request)) = retried {
                    token_hash = fresh.token_hash;
                    outcome = request.run(fresh.account, scope).await;
                }
            }
            (Some(_), None) => {
                let stop = Stop::error(format!(
                    "{} rejected the user's sign-in partway through this call. The sign-in \
                     has been renewed, but the call was not repeated because part of it may \
                     have taken effect; check before calling it again.",
                    state.info.name
                ));
                return abort(state, id, stop, started).await;
            }
            // The credential is gone: flagged below.
            (None, _) => {}
        }
    }
    match outcome {
        Ok(output) => {
            upstream::mark_ok(state, user_id, token_hash.as_deref()).await;
            let (outcome, result) = output.into_parts();
            let logged =
                log::finish(&state.db, id, Status::Ok, result, None, started.elapsed()).await;
            (outcome, logged)
        }
        Err(err) => {
            let stop = failed(state, user_id, token_hash.as_deref(), &err).await;
            abort(state, id, stop, started).await
        }
    }
}

/// Ends a call logged as `running` under `id` without running it.
pub(crate) async fn abort<S: Service>(
    state: &AppState<S>,
    id: Uuid,
    stop: Stop,
    started: Instant,
) -> (CallToolResult, sqlx::Result<ToolCall>) {
    let logged = log::finish(
        &state.db,
        id,
        stop.status,
        None,
        Some(&stop.message),
        started.elapsed(),
    )
    .await;
    (failure(stop.message), logged)
}
