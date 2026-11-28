use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, Icon, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool as Definition,
    },
    service::RequestContext,
};

use super::{pipeline, policy};
use crate::{
    oauth::AgentPrincipal,
    service::{ListContext, Listed, Service},
    state::AppState,
};

/// Added to the service's instructions when the outbox is enabled.
pub const OUTBOX_INSTRUCTIONS: &str = "\
The user sets this connection's permissions in the dashboard: some tools may be denied, and \
write tools may go to the user's outbox instead of running right away. The user reviews what \
is in their outbox, may edit it, and approves or discards it. Queuing an action there is a \
normal result: tell the user (with the link the result gives) and carry on, without polling \
for the outcome. If you need it later, call check_outbox with the tool_call_id. If you no \
longer want a queued action to run, withdraw it with discard_outbox before the user decides \
it. An action the user discarded is their decision, not a failure to work around.";

/// The MCP server for one request. Stateless: every request is authenticated
/// on its own and reads its session's permissions fresh.
pub struct Server<S: Service> {
    state: AppState<S>,
    instructions: String,
}

impl<S: Service> Server<S> {
    pub fn new(state: AppState<S>) -> Self {
        let info = state.info;
        let instructions = match state.features.outbox {
            true => format!("{}\n\n{OUTBOX_INSTRUCTIONS}", info.instructions.trim_end()),
            false => info.instructions.to_owned(),
        };
        Self {
            state,
            instructions,
        }
    }
}

impl<S: Service> ServerHandler for Server<S> {
    fn get_info(&self) -> ServerConfig {
        let info = self.state.info;
        let mut implementation = Implementation::new(info.slug, info.version).with_title(info.name);
        if let Some(icon) = info.icon {
            // Served from the dashboard's static files.
            implementation = implementation.with_icons(vec![
                Icon::new(format!("{}{icon}", self.state.config.public_url))
                    .with_mime_type("image/png")
                    .with_sizes(vec!["512x512".into()]),
            ]);
        }
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(implementation)
            .with_instructions(self.instructions.clone())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let principal = principal(&context)?;
        let session = pipeline::load_session(&self.state, principal).await?;
        let state = &self.state;
        let registry = state.tools();
        let decide =
            |tool| policy::default_decision(state.features, &session, tool, state.info.name);
        let tools = registry
            .configurable()
            .map(|tool| Listed {
                tool,
                decision: decide(tool),
            })
            .collect();
        let cx = ListContext {
            user_id: principal.user_id,
            session_id: principal.session_id,
            permissions: &session,
        };
        let mut listed = state
            .service
            .list_tools(&state.core, &cx, tools)
            .await
            .map_err(|err| {
                tracing::error!(error = ?err, "listing a session's tools");
                ErrorData::internal_error("internal error", None)
            })?;
        listed.extend(
            registry
                .all()
                .filter(|tool| tool.is_builtin() && !decide(tool).is_denied())
                .map(|tool| tool.definition()),
        );
        Ok(ListToolsResult::with_all_items(listed))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let principal = principal(&context)?;
        let args = request.arguments.unwrap_or_default();
        pipeline::call(&self.state, principal, &request.name, args)
            .await
            .map(Into::into)
    }

    fn get_tool(&self, name: &str) -> Option<Definition> {
        self.state.tools().find(name).map(|tool| tool.definition())
    }
}

/// The agent the bearer middleware authenticated; rmcp passes the HTTP
/// request parts through.
fn principal(context: &RequestContext<RoleServer>) -> Result<AgentPrincipal, ErrorData> {
    context
        .extensions
        .get::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<AgentPrincipal>())
        .copied()
        .ok_or_else(|| ErrorData::internal_error("request is not authenticated", None))
}
