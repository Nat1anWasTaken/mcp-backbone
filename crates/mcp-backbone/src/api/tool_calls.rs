use axum::{
    Json,
    extract::{Path, Query, State},
};
use chrono::{DateTime, Utc};
use rmcp::model::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    auth::CurrentUser,
    error::{AppError, AppResult},
    mcp::{
        ToolCall, ToolCallFilter, ToolCallStatus,
        log::{self},
        outbox,
    },
    service::Service,
    state::{AppState, Core},
};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;

#[derive(Deserialize)]
pub struct ListQuery {
    session_id: Option<Uuid>,
    status: Option<ToolCallStatus>,
    tool: Option<String>,
    before: Option<DateTime<Utc>>,
    limit: Option<i64>,
}

#[derive(Serialize)]
pub struct Page {
    pub(crate) items: Vec<ToolCall>,
    /// Pass as `before` for the next page; null on the last page.
    pub(crate) next_before: Option<DateTime<Utc>>,
}

pub async fn list(
    State(core): State<Core>,
    user: CurrentUser,
    Query(query): Query<ListQuery>,
) -> AppResult<Json<Page>> {
    let filter = ToolCallFilter {
        session_id: query.session_id,
        status: query.status,
        tool: query.tool,
        before: query.before,
        limit: query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
    };
    let items = log::list(&core.db, user.id, &filter).await?;
    let next_before = match items.last() {
        Some(last) if items.len() as i64 == filter.limit => Some(last.created_at),
        _ => None,
    };
    Ok(Json(Page { items, next_before }))
}

/// A call with what its outbox page needs to edit it.
#[derive(Serialize)]
pub struct Detail {
    #[serde(flatten)]
    pub(crate) call: ToolCall,
    /// The full arguments, which `arguments` may show truncated; null once
    /// the call has left the outbox and so cannot be edited.
    pub(crate) editable_arguments: Option<Value>,
    /// The tool, as `GET /api/tools` describes it: as it was when the call
    /// was queued while it is in the outbox, as it is now otherwise; null
    /// when neither is known.
    pub(crate) tool_info: Option<Value>,
    /// The tool's definition changed since the call was made; approving it
    /// needs `acknowledge_changes`.
    pub(crate) tool_changed: bool,
    /// The tool is no longer served, so the call cannot run.
    pub(crate) tool_removed: bool,
    /// The tool as it is now, when `tool_changed`, to review the call
    /// against before approving it.
    pub(crate) current_tool_info: Option<Value>,
}

pub async fn show<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Detail>> {
    let call = log::find(&state.db, user.id, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let queued = call.status == ToolCallStatus::Queued;
    let editable_arguments = match queued {
        true => outbox::arguments(&state, user.id, id).await?,
        false => None,
    };
    let registry = state.tools();
    let current = registry.find(&call.tool).filter(|tool| !tool.is_builtin());
    let snapshot = match queued {
        true => outbox::snapshot(&state.db, id).await?,
        false => None,
    };
    let tool_info = match (snapshot, current) {
        (Some(snapshot), _) => Some(snapshot),
        (None, Some(tool)) => Some(serde_json::to_value(tool).map_err(anyhow::Error::from)?),
        (None, None) => None,
    };
    let tool_changed = match (current, &call.tool_hash) {
        (Some(tool), Some(hash)) => tool.hash != *hash,
        _ => false,
    };
    let tool_removed = current.is_none();
    let current_tool_info = match (tool_changed, current) {
        (true, Some(tool)) => Some(serde_json::to_value(tool).map_err(anyhow::Error::from)?),
        _ => None,
    };
    Ok(Json(Detail {
        call,
        editable_arguments,
        tool_info,
        tool_changed,
        tool_removed,
        current_tool_info,
    }))
}

#[derive(Deserialize)]
pub struct Approval {
    /// Arguments the user changed, merged over the agent's.
    arguments: Option<JsonObject>,
    /// The user reviewed the call against its tool as it is now, which
    /// changed since the call was queued.
    #[serde(default)]
    acknowledge_changes: bool,
}

pub async fn approve<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    body: Option<Json<Approval>>,
) -> AppResult<Json<ToolCall>> {
    let (patch, acknowledged) = match body {
        Some(Json(approval)) => (approval.arguments, approval.acknowledge_changes),
        None => (None, false),
    };
    Ok(Json(
        outbox::approve(&state, user.id, id, patch.as_ref(), acknowledged).await?,
    ))
}

pub async fn discard<S: Service>(
    State(state): State<AppState<S>>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ToolCall>> {
    Ok(Json(outbox::discard(&state, user.id, id).await?))
}
