//! Turning operation results into MCP tool results.

use rmcp::model::{CallToolResult, ContentBlock};
use serde::Serialize;
use serde_json::Value;

use super::log;

/// The result of a tool call.
pub enum Output {
    /// Sent to the agent as pretty JSON, and as `structuredContent` when it
    /// is an object. `Output::Json(Value::Null)` reads as `null`, for a
    /// result that is literally nothing (e.g. no message found); unlike
    /// [`Output::json`], which turns `null` into [`Output::Done`].
    Json(Value),
    /// The operation returns nothing.
    Done,
    /// Content blocks of the service's making, e.g. a file as an embedded
    /// resource, and what the call log keeps of them instead.
    Content {
        content: Vec<ContentBlock>,
        logged: Option<Value>,
    },
    /// A whole tool result, sent as it is, e.g. one another MCP server
    /// returned. When it is an error (`isError`), the call is logged as
    /// one, with its text as the error. The log keeps its structured
    /// content, or else its text.
    Result(CallToolResult),
}

impl Output {
    /// `value` as JSON; `null` (e.g. from `()` or `None`) reads as "Done.".
    /// Return `Output::Json(Value::Null)` for a literal `null`.
    pub fn json(value: impl Serialize) -> Self {
        match serde_json::to_value(value) {
            Ok(Value::Null) => Self::Done,
            Ok(value) => Self::Json(value),
            Err(err) => {
                tracing::error!(error = %err, "serializing a tool result");
                Self::Json(Value::String(format!(
                    "The result could not be encoded: {err}"
                )))
            }
        }
    }

    /// The tool result, and what the call log keeps of it.
    pub fn into_parts(self) -> (CallToolResult, Option<Value>) {
        match self {
            Self::Json(value) => {
                let text = render(Some(&value));
                let mut result = success(text.clone());
                if value.is_object() {
                    result.structured_content = Some(value.clone());
                }
                (result, Some(log::bounded(value, &text)))
            }
            Self::Done => (success(render(None)), None),
            Self::Content { content, logged } => (CallToolResult::success(content), logged),
            Self::Result(result) => {
                let text = text_of(&result);
                let logged = match &result.structured_content {
                    Some(value) => Some(log::bounded(value.clone(), &value.to_string())),
                    None if text.is_empty() => None,
                    None => Some(log::bounded(Value::String(text.clone()), &text)),
                };
                (result, logged)
            }
        }
    }
}

/// How a successful result reads to the agent: pretty JSON, or "Done." for
/// operations that return nothing.
pub fn render(value: Option<&Value>) -> String {
    match value {
        Some(value) => serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
        None => "Done.".to_owned(),
    }
}

/// The text blocks of a result, one per line.
pub(crate) fn text_of(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn success(text: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

/// A tool result the agent sees as a failure.
pub fn failure(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

/// What a tool's operation may return.
pub trait IntoOutput {
    fn into_output(self) -> Output;
}

impl IntoOutput for Output {
    fn into_output(self) -> Output {
        self
    }
}

impl<T: Serialize> IntoOutput for T {
    fn into_output(self) -> Output {
        Output::json(self)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn text(result: &CallToolResult) -> &str {
        &result.content[0].as_text().unwrap().text
    }

    #[test]
    fn results_render_for_agents() {
        let (result, logged) = ().into_output().into_parts();
        assert_eq!(result.is_error, Some(false));
        assert_eq!(text(&result), "Done.");
        assert_eq!(logged, None);

        let (result, logged) = json!({ "id": 1 }).into_output().into_parts();
        assert_eq!(text(&result), "{\n  \"id\": 1\n}");
        assert_eq!(result.structured_content, Some(json!({ "id": 1 })));
        assert_eq!(logged, Some(json!({ "id": 1 })));

        // A literal null stays one.
        let (result, logged) = Output::Json(Value::Null).into_parts();
        assert_eq!(text(&result), "null");
        assert_eq!(result.structured_content, None);
        assert_eq!(logged, Some(Value::Null));

        let passed = CallToolResult::error(vec![ContentBlock::text("upstream says no")]);
        let (result, logged) = Output::Result(passed.clone()).into_parts();
        assert_eq!(result, passed);
        assert_eq!(logged, Some(json!("upstream says no")));
        let mut structured = success("{}".into());
        structured.structured_content = Some(json!({ "results": [] }));
        let (_, logged) = Output::Result(structured).into_parts();
        assert_eq!(logged, Some(json!({ "results": [] })));

        let (result, _) = vec![1, 2].into_output().into_parts();
        assert_eq!(result.structured_content, None);
        assert_eq!(failure("nope").is_error, Some(true));
    }
}
