//! The tool registry: the service's tools, plus `check_outbox` and
//! `discard_outbox` when the outbox is enabled.

use std::{collections::HashSet, future::Future, marker::PhantomData};

use futures::future::BoxFuture;
use rmcp::model::{JsonObject, Tool as Definition, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::output::{IntoOutput, Output};
use crate::service::Service;

/// Whether a tool only reads or also changes something. Write tools obey the
/// session's `read_only` and `use_outbox` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Read,
    Write,
}

/// What a tool does to the account; determines its [`Kind`] and MCP annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Read,
    /// Creates or changes something anew on every call (a new note, a sent
    /// message, a skipped track).
    Additive,
    /// Changes state; repeating the call changes nothing more.
    Idempotent,
    /// Removes or replaces something the user cannot get back; repeating it
    /// changes nothing more.
    Destructive,
}

impl Effect {
    pub fn kind(self) -> Kind {
        match self {
            Self::Read => Kind::Read,
            _ => Kind::Write,
        }
    }

    fn annotations(self, title: &str, open_world: bool) -> ToolAnnotations {
        let annotations = ToolAnnotations::with_title(title).open_world(open_world);
        match self {
            Self::Read => annotations.read_only(true),
            write => annotations
                .read_only(false)
                .destructive(write == Self::Destructive)
                .idempotent(write != Self::Additive),
        }
    }
}

/// A tool. Serializes as the dashboard's `ToolInfo`.
#[derive(Serialize)]
#[serde(bound = "")]
pub struct Tool<S: Service> {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub kind: Kind,
    /// What the tool does to the account.
    #[serde(skip)]
    pub effect: Effect,
    /// A write that removes or replaces something the user cannot get back.
    pub destructive: bool,
    /// For grouping in the dashboard, e.g. the API area it belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<&'static str>,
    pub input_schema: std::sync::Arc<JsonObject>,
    /// Hints for the dashboard's outbox editor, e.g. which fields are long
    /// text or may not be edited. Free-form JSON the dashboard reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui: Option<Value>,
    #[serde(skip)]
    definition: Definition,
    #[serde(skip)]
    pub(crate) action: Action<S>,
}

/// Parses tool arguments into a request.
pub(crate) type Parse<S> = dyn Fn(&Value) -> serde_json::Result<Box<dyn Call<S>>> + Send + Sync;

pub(crate) enum Action<S: Service> {
    /// An operation on the upstream account, subject to the session's permissions.
    Service(Box<Parse<S>>),
    /// `check_outbox`, which only reads the call log: every enabled session
    /// may call it, and it is not logged.
    CheckOutbox,
    /// `discard_outbox`, which only withdraws the session's own queued calls:
    /// every enabled session may call it, and it is not logged.
    DiscardOutbox,
}

/// What a request acts on, to check against the session's scope.
///
/// Every type has `()` as its target, which suits services without scopes.
/// Services with a scope implement it for their request types.
pub trait Targets<T> {
    fn targets(&self) -> T;
}

impl<R> Targets<()> for R {
    fn targets(&self) {}
}

/// A tool request with valid arguments, ready to run once it is permitted.
pub trait Call<S: Service>: Send + Sync {
    /// What the request acts on, checked against the session's scope.
    fn target(&self) -> S::Target;

    /// The request as the call log shows it (before the log bounds its size).
    fn log_arguments(&self) -> Value;

    /// The request in full, as the tool's arguments that parse back into
    /// it, so the outbox can keep it. Unlike [`Self::log_arguments`], this
    /// may hold file content and secrets.
    fn stored_arguments(&self) -> Value;

    /// The request with `patch` merged over its arguments, as the user edited
    /// it before approving. Fails with the reason the result is invalid.
    fn edited(&self, patch: &JsonObject) -> Result<Box<dyn Call<S>>, String>;

    /// One line on what the request does, for outbox notifications.
    fn summary(&self) -> Option<String>;

    /// Runs the request with the user's account, within `scope`.
    fn run(
        self: Box<Self>,
        account: S::Account,
        scope: S::Scope,
    ) -> BoxFuture<'static, Result<Output, S::Error>>;
}

/// Applies the user's edits to a request; see [`Call::edited`].
pub type Edit<R> = fn(&R, &JsonObject) -> Result<R, String>;

/// Serializes a request in full; see [`Call::stored_arguments`].
pub type Store<R> = fn(&R) -> Value;

/// Keys of a request's arguments a notification line is made of: who or what
/// it acts on, and what it says.
#[derive(Debug, Clone, Copy, Default)]
pub struct Summary {
    pub target: &'static [&'static str],
    pub content: &'static [&'static str],
}

/// Longest excerpt of a request's content a summary shows.
const SUMMARY_CHARS: usize = 120;

impl Summary {
    fn line(&self, arguments: &Value) -> Option<String> {
        let text = |key: &&str| match arguments.get(*key)? {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            Value::Array(items) => {
                let items: Vec<_> = items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(text) => Some(text.clone()),
                        Value::Number(number) => Some(number.to_string()),
                        _ => None,
                    })
                    .collect();
                (!items.is_empty()).then(|| items.join(", "))
            }
            _ => None,
        };
        let target = self.target.iter().find_map(text);
        let content = self.content.iter().find_map(text).map(|content| {
            let mut preview: String = content.chars().take(SUMMARY_CHARS).collect();
            if content.chars().count() > SUMMARY_CHARS {
                preview.push('…');
            }
            preview
        });
        match (target, content) {
            (Some(target), Some(content)) => Some(format!("→ {target}: {content}")),
            (Some(target), None) => Some(format!("→ {target}")),
            (None, Some(content)) => Some(content),
            (None, None) => None,
        }
    }
}

struct Prepared<R, F> {
    request: R,
    run: F,
    edit: Edit<R>,
    store: Store<R>,
    summary: Summary,
}

impl<S, R, F, Fut, T> Call<S> for Prepared<R, F>
where
    S: Service,
    R: Targets<S::Target> + Serialize + Send + Sync + 'static,
    F: FnOnce(S::Account, R, S::Scope) -> Fut + Copy + Send + Sync + 'static,
    Fut: Future<Output = Result<T, S::Error>> + Send + 'static,
    T: IntoOutput,
{
    fn target(&self) -> S::Target {
        self.request.targets()
    }

    fn log_arguments(&self) -> Value {
        serialized(&self.request)
    }

    fn stored_arguments(&self) -> Value {
        (self.store)(&self.request)
    }

    fn edited(&self, patch: &JsonObject) -> Result<Box<dyn Call<S>>, String> {
        Ok(Box::new(Self {
            request: (self.edit)(&self.request, patch)?,
            run: self.run,
            edit: self.edit,
            store: self.store,
            summary: self.summary,
        }))
    }

    fn summary(&self) -> Option<String> {
        self.summary.line(&serialized(&self.request))
    }

    fn run(
        self: Box<Self>,
        account: S::Account,
        scope: S::Scope,
    ) -> BoxFuture<'static, Result<Output, S::Error>> {
        let Self { request, run, .. } = *self;
        Box::pin(async move { Ok(run(account, request, scope).await?.into_output()) })
    }
}

/// A tool being defined; finish it with [`ToolSpec::run`] or one of its siblings.
///
/// ```ignore
/// Tool::new("get_note", Effect::Read, "Get a note", "Returns a note by ID.")
///     .group("notes")
///     .run(|account: Account, request: GetNote| async move { account.get_note(&request).await })
/// ```
#[must_use]
pub struct ToolSpec<S> {
    name: &'static str,
    effect: Effect,
    title: &'static str,
    description: &'static str,
    group: Option<&'static str>,
    ui: Option<Value>,
    summary: Summary,
    open_world: bool,
    service: PhantomData<fn() -> S>,
}

impl<S: Service> Tool<S> {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(
        name: &'static str,
        effect: Effect,
        title: &'static str,
        description: &'static str,
    ) -> ToolSpec<S> {
        ToolSpec {
            name,
            effect,
            title,
            description,
            group: None,
            ui: None,
            summary: Summary::default(),
            open_world: true,
            service: PhantomData,
        }
    }

    /// The MCP definition `tools/list` serves.
    pub fn definition(&self) -> Definition {
        self.definition.clone()
    }

    /// Whether a call may run again after the upstream service rejected the
    /// credential and it was renewed: every tool but an
    /// [`Effect::Additive`] one, which could have done part of its work
    /// before the rejection (uploaded a file, then failed to send it) and
    /// would do it twice.
    pub fn retry_safe(&self) -> bool {
        self.effect != Effect::Additive
    }

    pub(crate) fn is_builtin(&self) -> bool {
        !matches!(self.action, Action::Service(_))
    }

    fn builtin<R: JsonSchema + 'static>(
        name: &'static str,
        effect: Effect,
        title: &'static str,
        description: &'static str,
        action: Action<S>,
    ) -> Self {
        let annotations = effect.annotations(title, false);
        let definition = definition::<R>(name, title, description, annotations);
        Self {
            name,
            title,
            description,
            kind: effect.kind(),
            effect,
            destructive: effect == Effect::Destructive,
            group: None,
            input_schema: definition.input_schema.clone(),
            ui: None,
            definition,
            action,
        }
    }
}

impl<S: Service> ToolSpec<S> {
    /// Groups the tool in the dashboard.
    pub fn group(mut self, group: &'static str) -> Self {
        self.group = Some(group);
        self
    }

    /// Hints for the dashboard's outbox editor; see [`Tool::ui`].
    pub fn ui(mut self, ui: Value) -> Self {
        self.ui = Some(ui);
        self
    }

    /// Which argument keys outbox notifications describe the call with: the
    /// first of `target` that is set says what it acts on, the first of
    /// `content` what it says.
    pub fn summary(
        mut self,
        target: &'static [&'static str],
        content: &'static [&'static str],
    ) -> Self {
        self.summary = Summary { target, content };
        self
    }

    /// Marks the tool as acting only within this server (MCP `openWorldHint: false`).
    pub fn closed_world(mut self) -> Self {
        self.open_world = false;
        self
    }

    /// Finishes the tool with `run`, which gets the user's account and the
    /// parsed request.
    pub fn run<R, F, Fut, T>(self, run: F) -> Tool<S>
    where
        R: DeserializeOwned + Serialize + JsonSchema + Targets<S::Target> + Send + Sync + 'static,
        F: Fn(S::Account, R) -> Fut + Copy + Send + Sync + 'static,
        Fut: Future<Output = Result<T, S::Error>> + Send + 'static,
        T: IntoOutput,
    {
        self.run_scoped(move |account, request: R, _scope| run(account, request))
    }

    /// Finishes the tool with `run`, which also gets the session's scope,
    /// e.g. to leave out of a listing what the scope does not allow.
    pub fn run_scoped<R, F, Fut, T>(self, run: F) -> Tool<S>
    where
        R: DeserializeOwned + Serialize + JsonSchema + Targets<S::Target> + Send + Sync + 'static,
        F: Fn(S::Account, R, S::Scope) -> Fut + Copy + Send + Sync + 'static,
        Fut: Future<Output = Result<T, S::Error>> + Send + 'static,
        T: IntoOutput,
    {
        self.run_custom(run, merge::<R>, serialized::<R>)
    }

    /// Finishes a tool whose requests do not survive a serde round trip, so
    /// it applies edits with `edit` and serializes requests in full with
    /// `store`.
    pub fn run_custom<R, F, Fut, T>(self, run: F, edit: Edit<R>, store: Store<R>) -> Tool<S>
    where
        R: DeserializeOwned + Serialize + JsonSchema + Targets<S::Target> + Send + Sync + 'static,
        F: Fn(S::Account, R, S::Scope) -> Fut + Copy + Send + Sync + 'static,
        Fut: Future<Output = Result<T, S::Error>> + Send + 'static,
        T: IntoOutput,
    {
        let Self {
            name,
            effect,
            title,
            description,
            group,
            ui,
            summary,
            open_world,
            ..
        } = self;
        let annotations = effect.annotations(title, open_world);
        let definition = definition::<R>(name, title, description, annotations);
        Tool {
            name,
            title,
            description,
            kind: effect.kind(),
            effect,
            destructive: effect == Effect::Destructive,
            group,
            input_schema: definition.input_schema.clone(),
            ui,
            definition,
            action: Action::Service(Box::new(move |args| {
                let request = R::deserialize(args)?;
                Ok(Box::new(Prepared {
                    request,
                    run,
                    edit,
                    store,
                    summary,
                }))
            })),
        }
    }
}

fn definition<R: JsonSchema + 'static>(
    name: &'static str,
    title: &str,
    description: &'static str,
    annotations: ToolAnnotations,
) -> Definition {
    Definition::new(name, description, JsonObject::new())
        .with_title(title)
        .with_input_schema::<R>()
        .with_annotations(annotations)
}

fn serialized<R: Serialize>(request: &R) -> Value {
    serde_json::to_value(request).unwrap_or_default()
}

/// Edits a request by merging `patch` over its serialized arguments.
pub fn merge<R: Serialize + DeserializeOwned>(
    request: &R,
    patch: &JsonObject,
) -> Result<R, String> {
    let Ok(Value::Object(mut args)) = serde_json::to_value(request) else {
        return Err("this request cannot be edited".into());
    };
    args.extend(patch.clone());
    R::deserialize(Value::Object(args)).map_err(|err| err.to_string())
}

/// Arguments of tools that take none.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct NoArgs {}

/// Check on an action queued in the user's outbox.
#[derive(Deserialize, JsonSchema)]
pub struct CheckOutbox {
    /// The `tool_call_id` reported when the action was queued in the outbox.
    #[schemars(with = "String")]
    pub tool_call_id: uuid::Uuid,
}

/// Most actions one `discard_outbox` call may withdraw.
pub const MAX_DISCARDS: usize = 100;

/// Withdraw actions queued in the user's outbox.
#[derive(Deserialize, JsonSchema)]
pub struct DiscardOutbox {
    /// The `tool_call_id`s reported when the actions were queued in the outbox.
    #[schemars(with = "Vec<String>", length(min = 1, max = 100))]
    pub tool_call_ids: Vec<uuid::Uuid>,
}

pub const CHECK_OUTBOX: &str = "check_outbox";
pub const DISCARD_OUTBOX: &str = "discard_outbox";

fn check_outbox<S: Service>() -> Tool<S> {
    Tool::builtin::<CheckOutbox>(
        CHECK_OUTBOX,
        Effect::Read,
        "Check the outbox",
        "Says what became of an action queued in the user's outbox: its result if the user \
         approved it, or that it is still waiting, was discarded, or expired. Answers at once. \
         Queued actions need no follow-up, so call this only when you need the result, for \
         example after the user says they handled it, rather than polling.",
        Action::CheckOutbox,
    )
}

fn discard_outbox<S: Service>() -> Tool<S> {
    Tool::builtin::<DiscardOutbox>(
        DISCARD_OUTBOX,
        Effect::Destructive,
        "Discard from the outbox",
        "Withdraws actions this connection queued in the user's outbox that the user has not \
         decided yet, so they never run. Use it when a queued action is no longer wanted, for \
         example because it was a mistake or your plan changed. Actions already approved, \
         discarded or expired cannot be undone; for those it says what became of them.",
        Action::DiscardOutbox,
    )
}

/// Every tool of a service, in order, built-in tools last.
pub struct Registry<S: Service> {
    tools: Vec<Tool<S>>,
}

impl<S: Service> Registry<S> {
    /// The service's tools, plus the outbox tools if `outbox`. Panics on
    /// duplicate names, which is a bug in the service.
    pub fn new(mut tools: Vec<Tool<S>>, outbox: bool) -> Self {
        let mut names = HashSet::new();
        for tool in &tools {
            assert!(
                ![CHECK_OUTBOX, DISCARD_OUTBOX].contains(&tool.name),
                "{} is a built-in tool name",
                tool.name
            );
            assert!(names.insert(tool.name), "duplicate tool name {}", tool.name);
        }
        if outbox {
            tools.push(check_outbox());
            tools.push(discard_outbox());
        }
        Self { tools }
    }

    pub fn find(&self, name: &str) -> Option<&Tool<S>> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    pub fn all(&self) -> impl Iterator<Item = &Tool<S>> {
        self.tools.iter()
    }

    /// The service's tools, which the user can allow or not per session.
    pub fn configurable(&self) -> impl Iterator<Item = &Tool<S>> {
        self.all().filter(|tool| !tool.is_builtin())
    }

    /// Parses `args` for `tool`; `None` for the built-in tools.
    pub fn parse(
        &self,
        tool: &Tool<S>,
        args: &Value,
    ) -> Option<serde_json::Result<Box<dyn Call<S>>>> {
        match &tool.action {
            Action::Service(parse) => Some(parse(args)),
            _ => None,
        }
    }
}
