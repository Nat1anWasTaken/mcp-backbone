//! What a downstream MCP server provides: its upstream account, its tools,
//! and how sessions may be scoped.

use std::{fmt, future::Future};

use axum::Router;
use futures::future::Either;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    mcp::{Decision, Definition, Stop, Tool},
    sessions::{Permissions, ToolPolicy},
    state::{AppState, Core},
};

/// Static facts about a service.
#[derive(Debug)]
pub struct Info {
    /// Short lowercase identifier, e.g. `"hackmd"`. It is the OAuth scope,
    /// the MCP server name and part of the dashboard's cookie names.
    pub slug: &'static str,
    /// The upstream product's name as people read it, e.g. `"HackMD"`.
    pub name: &'static str,
    /// The service's own version, reported to MCP clients.
    pub version: &'static str,
    /// Dashboard path of a square PNG icon (e.g. `"/hackmd.png"`), shown by
    /// MCP clients, or `None`.
    pub icon: Option<&'static str>,
    /// Prefix of the dashboard cookies. Defaults to `{slug}mcp` when `None`.
    pub cookie_prefix: Option<&'static str>,
    /// Instructions for agents, sent with `initialize`. The framework adds a
    /// paragraph about the outbox when it is enabled.
    pub instructions: &'static str,
    /// Environment variables read as the sign-in allowlist when
    /// `ALLOWED_USERS` is not set, for services that had their own name for it.
    pub allowlist_env: &'static [&'static str],
    /// Largest MCP request body accepted, in bytes.
    pub max_request_bytes: usize,
}

impl Info {
    pub const DEFAULT_MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

    pub fn cookie_name(&self, suffix: &str) -> String {
        match self.cookie_prefix {
            Some(prefix) => format!("{prefix}_{suffix}"),
            None => format!("{}mcp_{suffix}", self.slug),
        }
    }
}

/// An upstream account handle and the hash of the credential it acts with,
/// so a failure seen with a stale credential cannot condemn a fresher one.
#[non_exhaustive]
pub struct Linked<A> {
    pub account: A,
    /// The hash of the credential in the [`links`](crate::links) store, or
    /// `None` for services that keep their link elsewhere.
    pub token_hash: Option<String>,
    /// Which of the user's links the credential is, for services that link
    /// several upstream accounts per user (see
    /// [`LinkStore::keyed`](crate::links::LinkStore::keyed)); `None` for
    /// the user's only link.
    pub link: Option<String>,
}

impl<A> Linked<A> {
    pub fn new(account: A, token_hash: impl Into<Option<String>>) -> Self {
        Self {
            account,
            token_hash: token_hash.into(),
            link: None,
        }
    }

    /// An account acting with the user's link `key`.
    pub fn keyed(
        account: A,
        key: impl Into<String>,
        token_hash: impl Into<Option<String>>,
    ) -> Self {
        Self {
            account,
            token_hash: token_hash.into(),
            link: Some(key.into()),
        }
    }
}

/// The call a service hook is asked about.
#[non_exhaustive]
pub struct CallContext<'a, S: Service> {
    pub user_id: Uuid,
    pub session_id: Uuid,
    /// The session's permissions, read as the call came in (or as the user
    /// approved it).
    pub permissions: &'a Permissions<S::Scope>,
    pub tool: &'a Tool<S>,
    /// Whether the call is one the user approved in their outbox, which
    /// now runs.
    pub approving: bool,
}

/// The `tools/list` request a service hook is asked about.
#[non_exhaustive]
pub struct ListContext<'a, S: Service> {
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub permissions: &'a Permissions<S::Scope>,
}

/// A service tool and what the session's permissions decide for its calls.
pub struct Listed<'a, S: Service> {
    pub tool: &'a Tool<S>,
    pub decision: Decision,
}

/// What an account is wanted for.
#[non_exhaustive]
pub struct AccountRequest<'a, S: Service> {
    pub user_id: Uuid,
    /// The agent session calling a tool; `None` for the dashboard.
    pub session_id: Option<Uuid>,
    /// The tool being called.
    pub tool: Option<&'a str>,
    /// What the call acts on, e.g. to pick which of the user's linked
    /// accounts to act with.
    pub target: Option<&'a S::Target>,
}

impl<'a, S: Service> AccountRequest<'a, S> {
    /// The account for `user_id`, with nothing else known.
    pub fn user(user_id: Uuid) -> Self {
        Self {
            user_id,
            session_id: None,
            tool: None,
            target: None,
        }
    }

    /// The account for `user_id` to act on `target`.
    pub fn target(user_id: Uuid, target: &'a S::Target) -> Self {
        Self {
            target: Some(target),
            ..Self::user(user_id)
        }
    }
}

/// Whether a tool call can reach the user's upstream account.
pub enum Access<A> {
    Ready(Linked<A>),
    /// The user never linked an account.
    NotLinked,
    /// The upstream service rejects the stored credential.
    NeedsRelink,
    /// The account can't be reached right now, for a reason the service
    /// knows (e.g. the upstream service is down). The message goes to the
    /// agent (or the dashboard) and the call is logged as an error; the
    /// link is left as it is.
    Unavailable(String),
}

/// How a failed upstream call ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The upstream service rejected the credential: it is refreshed once if
    /// the service can, and otherwise flagged `needs_relink`.
    Unauthorized,
    /// The upstream service refused this action; logged as `denied`.
    Denied(String),
    /// Anything else; the error's message goes to the agent.
    Other,
}

/// Why a scope check stopped a call.
pub enum Refusal<E> {
    /// The call may not run, with what to tell the agent.
    Stop(Stop),
    /// Checking needed the upstream service, which failed.
    Upstream(E),
}

impl<E> From<Stop> for Refusal<E> {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

/// The limits a user sets on which parts of their account a session may
/// reach, e.g. workspaces or chats. Stored as JSON per session.
pub trait Scope:
    Serialize + DeserializeOwned + Default + Clone + fmt::Debug + Send + Sync + Unpin + 'static
{
    /// Rejects a scope the dashboard sent, with the reason.
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }

    /// Whether the scope limits anything, so calls need checking at all.
    fn is_restricted(&self) -> bool;
}

/// For services without scopes. Stored as `{}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct NoScope {}

impl Scope for NoScope {
    fn is_restricted(&self) -> bool {
        false
    }
}

/// A downstream MCP server. See the crate docs for a full example.
pub trait Service: Sized + Send + Sync + 'static {
    /// What tools act with: a client for the user's upstream account.
    type Account: Send + 'static;
    /// The upstream client's error; its `Display` is what agents read.
    type Error: fmt::Display + Send + Sync + 'static;
    /// The per-session scope; [`NoScope`] when there is none.
    type Scope: Scope;
    /// What a request acts on, checked against the scope; `()` when there
    /// is no scope.
    type Target: Send + Sync + 'static;

    fn info(&self) -> &'static Info;

    /// Every tool, in the order clients and the dashboard list them.
    ///
    /// Services whose tools are only known at run time, such as a bridge to
    /// another MCP server, implement [`Self::catalog`] instead.
    fn tools(&self) -> Vec<Tool<Self>> {
        Vec::new()
    }

    /// The tools to serve, listed when the server starts (after
    /// [`Self::start`]) and whenever [`AppState::reload_tools`] is called;
    /// [`AppState::replace_tools`] serves a list the service already has.
    /// Defaults to [`Self::tools`]. Failing when the server starts stops it
    /// from starting.
    fn catalog(&self, core: &Core) -> impl Future<Output = anyhow::Result<Vec<Tool<Self>>>> + Send {
        let _ = core;
        let tools = self.tools();
        async move { Ok(tools) }
    }

    /// The user's upstream account, for one tool call. Services that pick
    /// among several accounts per call implement [`Self::account_for`]
    /// instead; by default no account is linked.
    fn account(
        &self,
        core: &Core,
        user_id: Uuid,
    ) -> impl Future<Output = anyhow::Result<Access<Self::Account>>> + Send {
        let _ = (core, user_id);
        async { Ok(Access::NotLinked) }
    }

    /// The account to act with for `request`: a tool call (with what it
    /// acts on) or a dashboard request through
    /// [`AppState::call_for`]. Defaults to [`Self::account`].
    fn account_for(
        &self,
        core: &Core,
        request: AccountRequest<'_, Self>,
    ) -> impl Future<Output = anyhow::Result<Access<Self::Account>>> + Send {
        self.account(core, request.user_id)
    }

    /// After the upstream service rejected the credential hashed
    /// `stale_hash`: a fresh account, if the credential could be renewed.
    ///
    /// - `Ok(Some(fresh))`: the call runs once more with it (tools that are
    ///   not [`Effect::Additive`](crate::Effect::Additive) only; see
    ///   [`Tool::retry_safe`](crate::Tool::retry_safe)), and a scope check
    ///   that was rejected is redone with it.
    /// - `Ok(None)`: the credential is really gone; the link is flagged
    ///   `needs_relink`.
    /// - `Err(_)`: renewing failed for now (e.g. the upstream service is
    ///   down); the call ends with a transient error and the link is left
    ///   as it is.
    ///
    /// Concurrent calls may refresh at once; serialize with
    /// [`LinkStore::lock`](crate::links::LinkStore::lock) and reload the link
    /// under it, using the stored credential if it no longer has
    /// `stale_hash` (another call renewed it already).
    fn refresh(
        &self,
        core: &Core,
        user_id: Uuid,
        stale_hash: Option<&str>,
    ) -> impl Future<Output = anyhow::Result<Option<Linked<Self::Account>>>> + Send {
        let _ = (core, user_id, stale_hash);
        async { Ok(None) }
    }

    /// Like [`Self::refresh`], for the user's link `link` (see
    /// [`Linked::link`]). Defaults to [`Self::refresh`], for services with
    /// one link per user.
    fn refresh_link(
        &self,
        core: &Core,
        user_id: Uuid,
        link: Option<&str>,
        stale_hash: Option<&str>,
    ) -> impl Future<Output = anyhow::Result<Option<Linked<Self::Account>>>> + Send {
        let _ = link;
        self.refresh(core, user_id, stale_hash)
    }

    /// Whether [`Self::refresh`] can ever succeed. When true, requests are
    /// kept so they can run again after a refresh.
    fn can_refresh(&self) -> bool {
        false
    }

    /// Classifies an upstream failure.
    fn classify(&self, error: &Self::Error) -> Failure {
        let _ = error;
        Failure::Other
    }

    /// Checks what a call acts on against the session's scope, before it
    /// runs or is queued. Only called when the scope
    /// [is restricted](Scope::is_restricted).
    fn check_target(
        &self,
        account: &Self::Account,
        scope: &Self::Scope,
        target: Self::Target,
    ) -> impl Future<Output = Result<(), Refusal<Self::Error>>> + Send {
        let _ = (account, scope, target);
        async { Ok(()) }
    }

    /// Has the last word on what becomes of a call, given what the
    /// session's permissions decided (`default`), before the call's
    /// account is loaded. Runs for every call of a service tool (not the
    /// built-in outbox tools), including calls the user approved in their
    /// outbox, where `cx.approving` is set and [`Decision::Outbox`] means
    /// the call runs. Defaults to `default`.
    ///
    /// Services can, for example, cap actions per linked account, or send
    /// calls on some targets to the outbox.
    fn decide(
        &self,
        core: &Core,
        cx: &CallContext<'_, Self>,
        target: &Self::Target,
        default: Decision,
    ) -> impl Future<Output = Decision> + Send {
        let _ = (core, cx, target);
        async move { default }
    }

    /// The definitions `tools/list` serves the session, given its service
    /// tools and what its permissions decide for each. The built-in outbox
    /// tools are listed after them. Defaults to the definitions of the
    /// tools that are not denied.
    ///
    /// A service may change definitions per session, e.g. to list the
    /// accounts the session may act on in a tool's schema, as long as
    /// what its tools accept stays what they check: calls are checked
    /// against the permissions as they are when the call comes in.
    fn list_tools<'a>(
        &'a self,
        core: &'a Core,
        cx: &'a ListContext<'a, Self>,
        tools: Vec<Listed<'a, Self>>,
    ) -> impl Future<Output = anyhow::Result<Vec<Definition>>> + Send + 'a {
        let _ = (core, cx);
        async move {
            Ok(tools
                .into_iter()
                .filter(|listed| !listed.decision.is_denied())
                .map(|listed| listed.tool.definition())
                .collect())
        }
    }

    /// Checks what a call acts on, with the account it will act with,
    /// before it runs or is queued. Defaults to [`Self::check_target`]
    /// when the session's scope [is restricted](Scope::is_restricted).
    fn check_call(
        &self,
        cx: &CallContext<'_, Self>,
        account: &Self::Account,
        target: Self::Target,
    ) -> impl Future<Output = Result<(), Refusal<Self::Error>>> + Send {
        let scope = &cx.permissions.scope.0;
        match scope.is_restricted() {
            true => Either::Left(self.check_target(account, scope, target)),
            false => Either::Right(std::future::ready(Ok(()))),
        }
    }

    /// The tool policy of sessions created from now on; `None` leaves new
    /// sessions on `allowed_tools` and `use_outbox`. The user's choice to
    /// use the outbox when they connect an agent applies on top: with it,
    /// classes this policy allows go to the outbox (all but reads); without
    /// it, classes this policy sends there are allowed.
    fn default_tool_policy(&self) -> Option<ToolPolicy> {
        None
    }

    /// Removes the user's link `key` when they disconnect it in the
    /// dashboard (`DELETE /api/links/{key}`), e.g. revoking its credential
    /// upstream first. Returns whether there was such a link. Defaults to
    /// deleting it from the [`links`](crate::links) store.
    fn unlink(
        &self,
        core: &Core,
        user_id: Uuid,
        key: &str,
    ) -> impl Future<Output = anyhow::Result<bool>> + Send {
        let store = crate::links::LinkStore::new(core);
        let key = key.to_owned();
        async move { Ok(store.keyed(&key).delete(user_id).await?) }
    }

    /// The link's state as `/api/me` reports it under `link`.
    fn link_status(
        &self,
        core: &Core,
        user_id: Uuid,
    ) -> impl Future<Output = anyhow::Result<Value>> + Send {
        let _ = user_id;
        let store = crate::links::LinkStore::new(core);
        async move { Ok(serde_json::to_value(store.status(user_id).await?)?) }
    }

    /// What the agent is told when no account is linked.
    fn not_linked_message(&self, core: &Core) -> String {
        format!(
            "No {} account is linked. Ask the user to sign in to the dashboard at {} and link \
             one.",
            self.info().name,
            core.config.public_url
        )
    }

    /// What the agent is told when the upstream service no longer accepts
    /// the stored credential.
    fn relink_message(&self, core: &Core) -> String {
        format!(
            "{} no longer accepts the user's sign-in. Ask the user to sign in to the dashboard \
             at {} again.",
            self.info().name,
            core.config.public_url
        )
    }

    /// Routes of the service's own: its sign-in under `/auth`, and dashboard
    /// API endpoints under `/api`. They get the framework's CSRF guard:
    /// mutating requests must be same-origin JSON.
    fn routes(&self) -> Router<AppState<Self>> {
        Router::new()
    }

    /// Routes without the CSRF guard, for requests that come from elsewhere
    /// and cannot be same-origin JSON, such as an upstream webhook or a
    /// form-posted OAuth callback. They authenticate requests themselves
    /// (a signature, a single-use `state`); never rely on the dashboard
    /// cookie in them.
    fn public_routes(&self) -> Router<AppState<Self>> {
        Router::new()
    }

    /// Runs once the database is migrated, before the server serves
    /// anything (and before [`Self::background`]), e.g. to set up what
    /// needs the database pool. Failing stops the server from starting.
    fn start(&self, core: &Core) -> impl Future<Output = anyhow::Result<()>> + Send {
        let _ = core;
        async { Ok(()) }
    }

    /// Starts background work, such as renewing credentials, once the
    /// server is up.
    fn background(&self, state: &AppState<Self>) {
        let _ = state;
    }

    /// Runs after the server stopped accepting requests, e.g. to close
    /// upstream connections cleanly.
    fn shutdown(&self) -> impl Future<Output = ()> + Send {
        async {}
    }
}
