//! The tool registry: the service's tools, plus `check_outbox` and
//! `discard_outbox` when the outbox is enabled.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
    future::Future,
    marker::PhantomData,
    sync::Arc,
};

use futures::future::BoxFuture;
use rmcp::model::{JsonObject, Tool as Definition, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};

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

    /// What a tool another MCP server defines does, judging by its
    /// annotations with the defaults MCP gives missing hints: a tool is a
    /// write unless `readOnlyHint` is true, destructive unless
    /// `destructiveHint` is false, and not idempotent unless
    /// `idempotentHint` is true. So a tool without annotations is
    /// [`Effect::Destructive`].
    ///
    /// Annotations are hints from the other server: services should let
    /// the user review tools they did not define.
    pub fn from_annotations(annotations: Option<&ToolAnnotations>) -> Self {
        let hint = |pick: fn(&ToolAnnotations) -> Option<bool>| annotations.and_then(pick);
        if hint(|a| a.read_only_hint) == Some(true) {
            return Self::Read;
        }
        match (
            hint(|a| a.destructive_hint).unwrap_or(true),
            hint(|a| a.idempotent_hint).unwrap_or(false),
        ) {
            (true, _) => Self::Destructive,
            (false, true) => Self::Idempotent,
            (false, false) => Self::Additive,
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

/// Text of a tool's definition: a literal for tools the service defines, or
/// owned for tools defined by data, such as another MCP server's.
pub type Text = Cow<'static, str>;

/// A tool. Serializes as the dashboard's `ToolInfo`.
#[derive(Serialize)]
#[serde(bound = "")]
pub struct Tool<S: Service> {
    pub name: Text,
    pub title: Text,
    pub description: Text,
    pub kind: Kind,
    /// What the tool does to the account.
    #[serde(skip)]
    pub effect: Effect,
    /// A write that removes or replaces something the user cannot get back.
    pub destructive: bool,
    /// For grouping in the dashboard, e.g. the API area it belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Text>,
    pub input_schema: Arc<JsonObject>,
    /// Hints for the dashboard's outbox editor, e.g. which fields are long
    /// text or may not be edited. Free-form JSON the dashboard reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui: Option<Value>,
    /// Whatever else the service tells its dashboard about the tool, e.g.
    /// when an upstream server first listed it. Free-form JSON.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
    /// Whether a call may run again after the credential was renewed; see
    /// [`Tool::retry_safe`].
    #[serde(rename = "retry_safe")]
    pub retries: bool,
    /// Identifies the definition: it changes whenever the definition does,
    /// so a call queued under an older one is noticed. Hex SHA-256 of the
    /// MCP definition's JSON.
    pub hash: String,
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
    group: Option<Text>,
    ui: Option<Value>,
    extra: Option<Value>,
    summary: Summary,
    open_world: bool,
    retries: Option<bool>,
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
            extra: None,
            summary: Summary::default(),
            open_world: true,
            retries: None,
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
    ///
    /// A tool may set it otherwise with [`ToolSpec::retry_safe`].
    pub fn retry_safe(&self) -> bool {
        self.retries
    }

    /// Whether `other` has the same definition and dashboard hints, so a
    /// call queued with one may run as the other.
    pub fn same_as(&self, other: &Self) -> bool {
        self.hash == other.hash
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
        Self::assemble(Parts {
            name: name.into(),
            title: title.into(),
            description: description.into(),
            effect,
            group: None,
            ui: None,
            extra: None,
            retries: effect != Effect::Additive,
            definition,
            action,
        })
    }

    fn assemble(parts: Parts<S>) -> Self {
        let Parts {
            name,
            title,
            description,
            effect,
            group,
            ui,
            extra,
            retries,
            definition,
            action,
        } = parts;
        let hash = hash(&definition, ui.as_ref());
        Self {
            name,
            title,
            description,
            kind: effect.kind(),
            effect,
            destructive: effect == Effect::Destructive,
            group,
            input_schema: definition.input_schema.clone(),
            ui,
            extra,
            retries,
            hash,
            definition,
            action,
        }
    }

    /// A tool defined by data, such as one another MCP server lists, which
    /// is served with `definition` as it is. `targets` says what a call's
    /// arguments act on, to check against the session's scope.
    ///
    /// Its arguments are only checked to be a JSON object: the tool's
    /// `run` (or the server it forwards to) validates them.
    pub fn raw(
        definition: Definition,
        effect: Effect,
        targets: impl Fn(&Definition, &JsonObject) -> S::Target + Send + Sync + 'static,
    ) -> RawToolSpec<S> {
        RawToolSpec {
            definition,
            effect,
            targets: Arc::new(targets),
            group: None,
            ui: None,
            extra: None,
            summary: Summary::default(),
            retries: None,
        }
    }
}

/// What a [`Tool`] is assembled from.
struct Parts<S: Service> {
    name: Text,
    title: Text,
    description: Text,
    effect: Effect,
    group: Option<Text>,
    ui: Option<Value>,
    extra: Option<Value>,
    retries: bool,
    definition: Definition,
    action: Action<S>,
}

/// Hex SHA-256 of a tool's definition and dashboard hints.
fn hash(definition: &Definition, ui: Option<&Value>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_vec(definition).unwrap_or_default());
    hasher.update([0]);
    hasher.update(serde_json::to_vec(&ui).unwrap_or_default());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl<S: Service> ToolSpec<S> {
    /// Groups the tool in the dashboard.
    pub fn group(mut self, group: impl Into<Text>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// What the service tells its dashboard about the tool; see [`Tool::extra`].
    pub fn extra(mut self, extra: Value) -> Self {
        self.extra = Some(extra);
        self
    }

    /// Whether a call may run again after the upstream service rejected the
    /// credential and it was renewed. Defaults to every tool but an
    /// [`Effect::Additive`] one; see [`Tool::retry_safe`].
    pub fn retry_safe(mut self, safe: bool) -> Self {
        self.retries = Some(safe);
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
            extra,
            summary,
            open_world,
            retries,
            ..
        } = self;
        let annotations = effect.annotations(title, open_world);
        let definition = definition::<R>(name, title, description, annotations);
        Tool::assemble(Parts {
            name: name.into(),
            title: title.into(),
            description: description.into(),
            effect,
            group,
            ui,
            extra,
            retries: retries.unwrap_or(effect != Effect::Additive),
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
        })
    }
}

/// A raw tool's request: the definition it was parsed against, and its
/// arguments as the agent (or the user, editing it in the outbox) gave them.
#[derive(Debug, Clone)]
pub struct RawRequest {
    pub tool: Arc<Definition>,
    pub arguments: JsonObject,
}

type RawTargets<S> = Arc<dyn Fn(&Definition, &JsonObject) -> <S as Service>::Target + Send + Sync>;

type RawRun<S> = Arc<
    dyn Fn(
            <S as Service>::Account,
            RawRequest,
            <S as Service>::Scope,
        ) -> BoxFuture<'static, Result<Output, <S as Service>::Error>>
        + Send
        + Sync,
>;

/// A tool defined by data being set up; see [`Tool::raw`]. Finish it with
/// [`RawToolSpec::run`].
#[must_use]
pub struct RawToolSpec<S: Service> {
    definition: Definition,
    effect: Effect,
    targets: RawTargets<S>,
    group: Option<Text>,
    ui: Option<Value>,
    extra: Option<Value>,
    summary: Summary,
    retries: Option<bool>,
}

impl<S: Service> RawToolSpec<S> {
    /// Groups the tool in the dashboard.
    pub fn group(mut self, group: impl Into<Text>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// Hints for the dashboard's outbox editor; see [`Tool::ui`].
    pub fn ui(mut self, ui: Value) -> Self {
        self.ui = Some(ui);
        self
    }

    /// What the service tells its dashboard about the tool; see [`Tool::extra`].
    pub fn extra(mut self, extra: Value) -> Self {
        self.extra = Some(extra);
        self
    }

    /// See [`ToolSpec::summary`].
    pub fn summary(
        mut self,
        target: &'static [&'static str],
        content: &'static [&'static str],
    ) -> Self {
        self.summary = Summary { target, content };
        self
    }

    /// See [`ToolSpec::retry_safe`].
    pub fn retry_safe(mut self, safe: bool) -> Self {
        self.retries = Some(safe);
        self
    }

    /// Finishes the tool with `run`, which gets the user's account, the
    /// request and the session's scope.
    pub fn run<F, Fut, T>(self, run: F) -> Tool<S>
    where
        F: Fn(S::Account, RawRequest, S::Scope) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T, S::Error>> + Send + 'static,
        T: IntoOutput,
    {
        let Self {
            definition,
            effect,
            targets,
            group,
            ui,
            extra,
            summary,
            retries,
        } = self;
        let run: RawRun<S> = Arc::new(move |account, request, scope| {
            let future = run(account, request, scope);
            Box::pin(async move { Ok(future.await?.into_output()) })
        });
        let shared = Arc::new(definition.clone());
        let title = definition
            .title
            .clone()
            .or_else(|| definition.annotations.as_ref()?.title.clone())
            .map_or_else(|| definition.name.clone(), Cow::Owned);
        Tool::assemble(Parts {
            name: definition.name.clone(),
            title,
            description: definition.description.clone().unwrap_or_default(),
            effect,
            group,
            ui,
            extra,
            retries: retries.unwrap_or(effect != Effect::Additive),
            definition,
            action: Action::Service(Box::new(move |args| {
                let Value::Object(arguments) = args else {
                    return Err(serde::de::Error::custom("arguments must be a JSON object"));
                };
                Ok(Box::new(RawCall {
                    request: RawRequest {
                        tool: shared.clone(),
                        arguments: arguments.clone(),
                    },
                    targets: targets.clone(),
                    run: run.clone(),
                    summary,
                }))
            })),
        })
    }
}

struct RawCall<S: Service> {
    request: RawRequest,
    targets: RawTargets<S>,
    run: RawRun<S>,
    summary: Summary,
}

impl<S: Service> Call<S> for RawCall<S> {
    fn target(&self) -> S::Target {
        (self.targets)(&self.request.tool, &self.request.arguments)
    }

    fn log_arguments(&self) -> Value {
        Value::Object(self.request.arguments.clone())
    }

    fn stored_arguments(&self) -> Value {
        self.log_arguments()
    }

    fn edited(&self, patch: &JsonObject) -> Result<Box<dyn Call<S>>, String> {
        let mut request = self.request.clone();
        request.arguments.extend(patch.clone());
        Ok(Box::new(Self {
            request,
            targets: self.targets.clone(),
            run: self.run.clone(),
            summary: self.summary,
        }))
    }

    fn summary(&self) -> Option<String> {
        self.summary.line(&self.log_arguments())
    }

    fn run(
        self: Box<Self>,
        account: S::Account,
        scope: S::Scope,
    ) -> BoxFuture<'static, Result<Output, S::Error>> {
        (self.run)(account, self.request, scope)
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

/// Why a set of tools cannot be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// Two tools have this name.
    Duplicate(String),
    /// A tool has the name of a built-in tool.
    Reserved(String),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duplicate(name) => write!(f, "duplicate tool name {name}"),
            Self::Reserved(name) => write!(f, "{name} is a built-in tool name"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// How the tools changed when they were replaced, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ToolsDiff {
    pub added: Vec<String>,
    /// Tools whose definition or dashboard hints changed.
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

impl ToolsDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

/// Every tool of a service, in order, built-in tools last.
pub struct Registry<S: Service> {
    tools: Vec<Arc<Tool<S>>>,
    index: HashMap<Text, usize>,
}

impl<S: Service> Registry<S> {
    /// The service's tools, plus the outbox tools if `outbox`. Panics on
    /// duplicate names, which is a bug in the service; see [`Self::try_new`]
    /// for tools defined by data.
    pub fn new(tools: Vec<Tool<S>>, outbox: bool) -> Self {
        Self::try_new(tools, outbox).unwrap_or_else(|err| panic!("{err}"))
    }

    /// The service's tools, plus the outbox tools if `outbox`, unless two
    /// share a name or one has a built-in tool's.
    pub fn try_new(mut tools: Vec<Tool<S>>, outbox: bool) -> Result<Self, RegistryError> {
        let mut names = HashSet::new();
        for tool in &tools {
            if [CHECK_OUTBOX, DISCARD_OUTBOX].contains(&tool.name.as_ref()) {
                return Err(RegistryError::Reserved(tool.name.to_string()));
            }
            if !names.insert(tool.name.clone()) {
                return Err(RegistryError::Duplicate(tool.name.to_string()));
            }
        }
        if outbox {
            tools.push(check_outbox());
            tools.push(discard_outbox());
        }
        let index = tools
            .iter()
            .enumerate()
            .map(|(at, tool)| (tool.name.clone(), at))
            .collect();
        Ok(Self {
            tools: tools.into_iter().map(Arc::new).collect(),
            index,
        })
    }

    pub fn find(&self, name: &str) -> Option<&Tool<S>> {
        self.get(name).map(Arc::as_ref)
    }

    /// The tool `name`, to keep beyond this registry's lifetime.
    pub fn get(&self, name: &str) -> Option<&Arc<Tool<S>>> {
        self.index.get(name).map(|&at| &self.tools[at])
    }

    pub fn all(&self) -> impl Iterator<Item = &Tool<S>> {
        self.tools.iter().map(Arc::as_ref)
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
        tool.parse(args)
    }

    /// How the service's tools changed from `self` to `next`.
    pub fn diff(&self, next: &Self) -> ToolsDiff {
        let mut diff = ToolsDiff::default();
        for tool in next.configurable() {
            match self.find(&tool.name) {
                None => diff.added.push(tool.name.to_string()),
                Some(old) if !old.same_as(tool) => diff.changed.push(tool.name.to_string()),
                Some(_) => {}
            }
        }
        for tool in self.configurable() {
            if next.find(&tool.name).is_none() {
                diff.removed.push(tool.name.to_string());
            }
        }
        diff
    }
}

impl<S: Service> Tool<S> {
    /// Parses `args` into a request; `None` for the built-in tools.
    pub(crate) fn parse(&self, args: &Value) -> Option<serde_json::Result<Box<dyn Call<S>>>> {
        match &self.action {
            Action::Service(parse) => Some(parse(args)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use rmcp::model::ToolAnnotations;

    use super::*;
    use crate::testing::{TestService, raw_tool, test_tools};

    #[test]
    fn effects_follow_annotations_with_mcp_defaults() {
        let effect = |annotations: ToolAnnotations| Effect::from_annotations(Some(&annotations));
        assert_eq!(Effect::from_annotations(None), Effect::Destructive);
        assert_eq!(effect(ToolAnnotations::new()), Effect::Destructive);
        assert_eq!(effect(ToolAnnotations::new().read_only(true)), Effect::Read);
        // A read-only tool's other hints mean nothing.
        assert_eq!(
            effect(ToolAnnotations::new().read_only(true).destructive(true)),
            Effect::Read
        );
        assert_eq!(
            effect(ToolAnnotations::new().read_only(false)),
            Effect::Destructive
        );
        assert_eq!(
            effect(ToolAnnotations::new().destructive(false)),
            Effect::Additive
        );
        assert_eq!(
            effect(ToolAnnotations::new().destructive(false).idempotent(true)),
            Effect::Idempotent
        );
        assert_eq!(
            effect(ToolAnnotations::new().destructive(true).idempotent(false)),
            Effect::Destructive
        );
    }

    #[test]
    fn registries_refuse_clashing_names_and_diff_by_definition() {
        let tools = |raw: Vec<Tool<TestService>>| {
            let mut tools = test_tools();
            tools.extend(raw);
            tools
        };
        let clash = tools(vec![raw_tool("get_note", None)]);
        assert_eq!(
            Registry::try_new(clash, true).err(),
            Some(RegistryError::Duplicate("get_note".into()))
        );
        let reserved = tools(vec![raw_tool("discard_outbox", None)]);
        assert_eq!(
            Registry::try_new(reserved, false).err(),
            Some(RegistryError::Reserved("discard_outbox".into()))
        );

        let before =
            Registry::try_new(tools(vec![raw_tool("a", None), raw_tool("b", None)]), true).unwrap();
        let read_only = ToolAnnotations::new().read_only(true);
        let after = Registry::try_new(
            tools(vec![raw_tool("a", Some(read_only)), raw_tool("c", None)]),
            true,
        )
        .unwrap();
        let diff = before.diff(&after);
        assert_eq!(diff.added, ["c"]);
        assert_eq!(diff.changed, ["a"]);
        assert_eq!(diff.removed, ["b"]);
        assert!(before.diff(&before).is_empty());
        // The same definition hashes the same, so it is no change.
        let again =
            Registry::try_new(tools(vec![raw_tool("a", None), raw_tool("b", None)]), true).unwrap();
        assert!(before.diff(&again).is_empty());
        assert!(after.find("a").unwrap().kind == Kind::Read);
        assert!(after.get("c").is_some() && after.get("check_outbox").is_some());
    }

    #[test]
    fn raw_requests_edit_by_merging() {
        let tool = raw_tool("upstream_purge", None);
        let call = tool
            .parse(&serde_json::json!({ "folder": "work", "fail": false }))
            .unwrap()
            .unwrap();
        let patch = serde_json::json!({ "fail": true });
        let edited = call.edited(patch.as_object().unwrap()).unwrap();
        assert_eq!(
            edited.stored_arguments(),
            serde_json::json!({ "folder": "work", "fail": true })
        );
        assert!(tool.parse(&serde_json::json!([1])).unwrap().is_err());
        assert_eq!(tool.title, "upstream_purge");
        assert!(tool.retry_safe());
    }
}
