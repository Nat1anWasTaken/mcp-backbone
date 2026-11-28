//! The `tool_calls` table: every MCP tool call, as the dashboard shows it.
//!
//! Arguments and results are stored bounded: long strings are cut, file
//! content (long base64, or any very long string) is replaced by its length,
//! and oversized JSON is replaced by a marked preview.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use super::tools::Tool;
use crate::{oauth::AgentPrincipal, service::Service};

const MAX_STRING_CHARS: usize = 2000;
/// Longer strings of parsed arguments are logged by length only, as are
/// long ones that look like base64: they are file content, not text a
/// person reads.
const MAX_TEXT_CHARS: usize = 8 * 1024;
/// Strings of arguments that did not parse may be anything, such as file
/// content; longer ones are logged by length only.
const MAX_RAW_STRING_CHARS: usize = 256;
const MAX_JSON_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Status {
    Running,
    Ok,
    Error,
    Denied,
    Queued,
    Discarded,
    Expired,
}

/// A logged call, as served by `/api/tool-calls`.
#[derive(Debug, Serialize, FromRow)]
pub struct ToolCall {
    pub id: Uuid,
    pub session_id: Uuid,
    pub session_name: String,
    pub tool: String,
    pub arguments: Value,
    /// The agent's arguments, when the user edited them before approving.
    pub original_arguments: Option<Value>,
    pub status: Status,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub duration_ms: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub outbox_expires_at: Option<DateTime<Utc>>,
    pub decided_at: Option<DateTime<Utc>>,
    /// The hash of the tool's definition when it was called (see
    /// [`Tool::hash`]); `None` for calls logged before hashes were.
    pub tool_hash: Option<String>,
}

/// The parts of a call known before it runs.
pub struct NewCall {
    user_id: Uuid,
    session_id: Uuid,
    tool: String,
    tool_hash: String,
    arguments: Value,
}

impl NewCall {
    /// A call of `tool` with its parsed arguments, as the request logs them.
    pub fn new<S: Service>(principal: AgentPrincipal, tool: &Tool<S>, arguments: &Value) -> Self {
        Self::with(principal, tool, redact(arguments, truncate))
    }

    /// A call of `tool` whose arguments did not parse.
    pub fn unparsed<S: Service>(
        principal: AgentPrincipal,
        tool: &Tool<S>,
        arguments: &Value,
    ) -> Self {
        Self::with(principal, tool, redact_raw(arguments))
    }

    fn with<S: Service>(principal: AgentPrincipal, tool: &Tool<S>, arguments: Value) -> Self {
        Self::named(principal, &tool.name, &tool.hash, arguments)
    }

    fn named(principal: AgentPrincipal, tool: &str, hash: &str, arguments: Value) -> Self {
        let text = arguments.to_string();
        Self {
            user_id: principal.user_id,
            session_id: principal.session_id,
            tool: tool.to_owned(),
            tool_hash: hash.to_owned(),
            arguments: bounded(arguments, &text),
        }
    }
}

/// Arguments that did not parse, as the log keeps them: they may be
/// anything, so only short strings stay.
fn redact_raw(arguments: &Value) -> Value {
    redact(arguments, |text| match text.chars().count() {
        ..=MAX_RAW_STRING_CHARS => text.to_owned(),
        chars => format!("[{chars} characters]"),
    })
}

/// Parsed arguments as the log keeps them: long strings truncated, and the
/// whole bounded in size.
pub fn logged_arguments(arguments: &Value) -> Value {
    let arguments = redact(arguments, truncate);
    let text = arguments.to_string();
    bounded(arguments, &text)
}

/// Filters for listing the call log.
pub struct Filter {
    pub session_id: Option<Uuid>,
    pub status: Option<Status>,
    pub tool: Option<String>,
    pub before: Option<DateTime<Utc>>,
    pub limit: i64,
}

/// A query for [`ToolCall`]s from `$source`, a table or CTE aliased as `t`.
macro_rules! select_calls {
    ($with:literal, $source:literal, $clauses:literal) => {
        concat!(
            $with,
            " SELECT t.id, t.agent_session_id AS session_id, s.name AS session_name, t.tool,
                     t.arguments, t.original_arguments, t.status, t.result, t.error, t.duration_ms, t.created_at,
                     t.outbox_expires_at, t.decided_at, t.tool_hash
              FROM ",
            $source,
            " t JOIN agent_sessions s ON s.id = t.agent_session_id ",
            $clauses
        )
    };
}

/// Logs a call that ended before running, e.g. because it was denied.
pub async fn record(
    db: &PgPool,
    call: &NewCall,
    status: Status,
    error: &str,
    duration: Duration,
) -> sqlx::Result<()> {
    insert(db, call, status, Some((error, duration)), None).await?;
    Ok(())
}

/// Logs a call that is about to run.
pub async fn start(db: &PgPool, call: &NewCall) -> sqlx::Result<Uuid> {
    insert(db, call, Status::Running, None, None).await
}

/// Logs a call, as `id`, that waits in the outbox until `expires_at`.
pub async fn start_queued(
    db: impl PgExecutor<'_>,
    id: Uuid,
    call: &NewCall,
    expires_at: DateTime<Utc>,
) -> sqlx::Result<()> {
    insert_as(db, id, call, Status::Queued, None, Some(expires_at)).await
}

async fn insert(
    db: &PgPool,
    call: &NewCall,
    status: Status,
    ended: Option<(&str, Duration)>,
    outbox_expires_at: Option<DateTime<Utc>>,
) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    insert_as(db, id, call, status, ended, outbox_expires_at).await?;
    Ok(id)
}

async fn insert_as(
    db: impl PgExecutor<'_>,
    id: Uuid,
    call: &NewCall,
    status: Status,
    ended: Option<(&str, Duration)>,
    outbox_expires_at: Option<DateTime<Utc>>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO tool_calls (id, user_id, agent_session_id, tool, arguments, status, error,
                                 duration_ms, outbox_expires_at, tool_hash)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(call.user_id)
    .bind(call.session_id)
    .bind(&call.tool)
    .bind(&call.arguments)
    .bind(status)
    .bind(ended.map(|(error, _)| error))
    .bind(ended.map(|(_, duration)| millis(duration)))
    .bind(outbox_expires_at)
    .bind(&call.tool_hash)
    .execute(db)
    .await?;
    Ok(())
}

/// Records how a running call ended. `result` must already be bounded.
pub async fn finish(
    db: &PgPool,
    id: Uuid,
    status: Status,
    result: Option<Value>,
    error: Option<&str>,
    duration: Duration,
) -> sqlx::Result<ToolCall> {
    sqlx::query_as(select_calls!(
        "WITH updated AS (
             UPDATE tool_calls SET status = $2, result = $3, error = $4, duration_ms = $5
             WHERE id = $1 RETURNING *
         )",
        "updated",
        ""
    ))
    .bind(id)
    .bind(status)
    .bind(result)
    .bind(error)
    .bind(millis(duration))
    .fetch_one(db)
    .await
}

/// Moves the user's call that is still in the outbox to `to`, with the
/// arguments the user `edited` it to, if any. At most one concurrent caller
/// gets the updated call.
pub async fn decide(
    db: &PgPool,
    user_id: Uuid,
    id: Uuid,
    to: Status,
    edited: Option<&Value>,
) -> sqlx::Result<Option<ToolCall>> {
    let edited = edited.map(logged_arguments);
    sqlx::query_as(select_calls!(
        "WITH updated AS (
             UPDATE tool_calls
             SET status = $3, decided_at = now(),
                 original_arguments = CASE WHEN $4::jsonb IS NULL THEN NULL ELSE arguments END,
                 arguments = coalesce($4::jsonb, arguments)
             WHERE id = $1 AND user_id = $2 AND status = 'queued'
               AND outbox_expires_at > now()
             RETURNING *
         )",
        "updated",
        ""
    ))
    .bind(id)
    .bind(user_id)
    .bind(to)
    .bind(edited)
    .fetch_optional(db)
    .await
}

/// Discards the calls among `ids` that session `session_id` left undecided in
/// the user's outbox, as the agent asked. Returns the ones it discarded; as
/// with [`decide`], a call the user decides concurrently goes one way only.
pub async fn discard_queued(
    db: &PgPool,
    user_id: Uuid,
    session_id: Uuid,
    ids: &[Uuid],
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "UPDATE tool_calls SET status = 'discarded', decided_at = now()
         WHERE id = ANY($3) AND user_id = $1 AND agent_session_id = $2
           AND status = 'queued' AND outbox_expires_at > now()
         RETURNING id",
    )
    .bind(user_id)
    .bind(session_id)
    .bind(ids)
    .fetch_all(db)
    .await
}

/// Expires every call whose outbox window closed undecided. Returns how
/// many it expired.
pub async fn expire_lapsed(db: &PgPool) -> sqlx::Result<u64> {
    let result = sqlx::query(
        "UPDATE tool_calls SET status = 'expired', decided_at = now()
         WHERE status = 'queued' AND outbox_expires_at <= now()",
    )
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}

/// Settles calls a previous process left running: they stopped with it.
/// Calls in the outbox wait on, their requests stored with them.
pub async fn settle_interrupted(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE tool_calls SET status = 'error', error = 'interrupted by a server restart'
         WHERE status = 'running'",
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn find(db: &PgPool, user_id: Uuid, id: Uuid) -> sqlx::Result<Option<ToolCall>> {
    sqlx::query_as(select_calls!(
        "",
        "tool_calls",
        "WHERE t.user_id = $1 AND t.id = $2"
    ))
    .bind(user_id)
    .bind(id)
    .fetch_optional(db)
    .await
}

/// The user's calls, newest first.
pub async fn list(db: &PgPool, user_id: Uuid, filter: &Filter) -> sqlx::Result<Vec<ToolCall>> {
    sqlx::query_as(select_calls!(
        "",
        "tool_calls",
        "WHERE t.user_id = $1 AND ($2::uuid IS NULL OR t.agent_session_id = $2)
           AND ($3::text IS NULL OR t.status = $3)
           AND ($4::timestamptz IS NULL OR t.created_at < $4)
           AND ($6::text IS NULL OR t.tool = $6)
         ORDER BY t.created_at DESC
         LIMIT $5"
    ))
    .bind(user_id)
    .bind(filter.session_id)
    .bind(filter.status)
    .bind(filter.before)
    .bind(filter.limit)
    .bind(&filter.tool)
    .fetch_all(db)
    .await
}

fn millis(duration: Duration) -> i32 {
    i32::try_from(duration.as_millis()).unwrap_or(i32::MAX)
}

/// A copy of `value` with every string replaced by `string(it)`.
fn redact(value: &Value, string: impl Fn(&str) -> String + Copy) -> Value {
    match value {
        Value::String(text) => Value::String(string(text)),
        Value::Array(items) => items.iter().map(|item| redact(item, string)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| (key.clone(), redact(value, string)))
            .collect(),
        other => other.clone(),
    }
}

fn truncate(text: &str) -> String {
    let Some((end, _)) = text.char_indices().nth(MAX_STRING_CHARS) else {
        return text.to_owned();
    };
    let chars = text.chars().count();
    if chars > MAX_TEXT_CHARS || looks_like_base64(text) {
        return format!("[{chars} characters]");
    }
    format!("{}… [{chars} characters in total]", &text[..end])
}

/// Whether `text` is base64 (standard or URL-safe, maybe wrapped in lines),
/// or a `data:` URL of it.
fn looks_like_base64(text: &str) -> bool {
    let data = text
        .strip_prefix("data:")
        .and_then(|url| url.split_once(','))
        .map_or(text, |(_, data)| data);
    data.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(byte, b'+' | b'/' | b'=' | b'-' | b'_' | b'\r' | b'\n')
    })
}

/// `value`, or a marked preview of `rendered` (any serialization of it) if
/// that is longer than [`MAX_JSON_BYTES`].
pub fn bounded(value: Value, rendered: &str) -> Value {
    if rendered.len() <= MAX_JSON_BYTES {
        return value;
    }
    json!({
        "truncated": true,
        "bytes": rendered.len(),
        "preview": &rendered[..rendered.floor_char_boundary(MAX_JSON_BYTES)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal() -> AgentPrincipal {
        AgentPrincipal {
            user_id: Uuid::nil(),
            session_id: Uuid::nil(),
        }
    }

    #[test]
    fn cuts_long_strings() {
        let long = "é".repeat(MAX_STRING_CHARS + 5);
        let arguments = json!({
            "peer": "me",
            "text": long,
            "nested": [{ "caption": "short" }],
        });
        let redacted = NewCall::named(
            principal(),
            "send_message",
            "",
            redact(&arguments, truncate),
        )
        .arguments;
        assert_eq!(redacted["peer"], "me");
        assert_eq!(redacted["nested"], json!([{ "caption": "short" }]));
        let text = redacted["text"].as_str().unwrap();
        assert!(text.starts_with(&"é".repeat(MAX_STRING_CHARS)));
        assert!(text.ends_with("… [2005 characters in total]"));
    }

    #[test]
    fn logs_file_content_by_length() {
        let base64 = "QUJD".repeat(MAX_STRING_CHARS);
        let wrapped = "QUJD\n".repeat(MAX_STRING_CHARS);
        let data_url = format!("data:image/png;base64,{base64}");
        let huge_text = "word ".repeat(MAX_TEXT_CHARS);
        let arguments = json!({
            "file": base64,
            "wrapped": wrapped,
            "image": data_url,
            "text": huge_text,
            "short_base64": "QUJD",
        });
        let logged =
            NewCall::named(principal(), "send_file", "", redact(&arguments, truncate)).arguments;
        assert_eq!(
            logged,
            json!({
                "file": format!("[{} characters]", 4 * MAX_STRING_CHARS),
                "wrapped": format!("[{} characters]", 5 * MAX_STRING_CHARS),
                "image": format!("[{} characters]", data_url.len()),
                "text": format!("[{} characters]", 5 * MAX_TEXT_CHARS),
                "short_base64": "QUJD",
            })
        );

        // Long prose under the limit is still cut, not hidden.
        let prose = "a b ".repeat(MAX_STRING_CHARS);
        let logged = logged_arguments(&json!({ "text": prose }));
        let text = logged["text"].as_str().unwrap();
        assert!(text.starts_with("a b a b"));
        assert!(text.ends_with(&format!("… [{} characters in total]", prose.len())));
    }

    #[test]
    fn logs_unparsed_arguments_conservatively() {
        let arguments = json!({
            "peer": "me",
            "base64": "QUJD".repeat(100),
            "list": ["x".repeat(MAX_RAW_STRING_CHARS), 7],
        });
        let logged = NewCall::named(principal(), "send_file", "", redact_raw(&arguments)).arguments;
        assert_eq!(
            logged,
            json!({
                "peer": "me",
                "base64": "[400 characters]",
                "list": ["x".repeat(MAX_RAW_STRING_CHARS), 7],
            })
        );
    }

    #[test]
    fn bounds_large_json() {
        let small = json!({ "id": 1 });
        assert_eq!(bounded(small.clone(), &small.to_string()), small);

        let large = json!(vec!["ü".repeat(100); 200]);
        let rendered = large.to_string();
        let bounded = bounded(large, &rendered);
        assert_eq!(bounded["truncated"], true);
        assert_eq!(bounded["bytes"], rendered.len());
        let preview = bounded["preview"].as_str().unwrap();
        assert!(preview.len() <= MAX_JSON_BYTES && preview.len() > MAX_JSON_BYTES - 4);
    }
}
