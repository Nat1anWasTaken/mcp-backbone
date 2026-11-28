use std::{
    ops::Deref,
    sync::{Arc, PoisonError, RwLock},
};

use axum::extract::FromRef;
use dashmap::DashMap;
use sqlx::PgPool;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    config::Config,
    mcp::{Registry, RegistryError, Tool, ToolsDiff},
    oauth::ClientAssertions,
    service::{Info, Service},
    sessions::ToolPolicy,
};

/// Which optional parts of the framework a service turned on.
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct Features {
    /// Write tools may wait in the user's outbox for approval.
    pub outbox: bool,
    /// The dashboard can subscribe to Web Push notifications.
    pub push: bool,
}

/// One lock per user, for work that must not run twice at once, such as
/// refreshing a credential.
pub type UserLocks = Arc<DashMap<Uuid, Arc<Mutex<()>>>>;

/// One lock per keyed link (see [`LinkStore::keyed`](crate::links::LinkStore::keyed)).
pub type LinkLocks = Arc<DashMap<(Uuid, String), Arc<Mutex<()>>>>;

/// The state the framework's own handlers need. Every field is cheap to clone.
#[derive(Clone)]
pub struct Core {
    pub config: Arc<Config>,
    pub info: &'static Info,
    pub db: PgPool,
    /// For outgoing requests that need no SSRF guard; see [`crate::net`]
    /// for fetching URLs users or clients supply.
    pub http: reqwest::Client,
    pub features: Features,
    pub user_locks: UserLocks,
    pub link_locks: LinkLocks,
    /// What [`Service::default_tool_policy`] gives new sessions.
    pub(crate) default_tool_policy: Option<Arc<ToolPolicy>>,
    pub(crate) client_assertions: Arc<ClientAssertions>,
    #[cfg(feature = "push")]
    pub(crate) push: Option<crate::push::Push>,
}

impl Core {
    pub fn new(config: Arc<Config>, info: &'static Info, db: PgPool, features: Features) -> Self {
        Self {
            config,
            info,
            db,
            http: reqwest::Client::new(),
            features,
            user_locks: UserLocks::default(),
            link_locks: LinkLocks::default(),
            default_tool_policy: None,
            client_assertions: Default::default(),
            #[cfg(feature = "push")]
            push: None,
        }
    }

    /// The lock for `user_id`'s exclusive work.
    pub fn user_lock(&self, user_id: Uuid) -> Arc<Mutex<()>> {
        self.user_locks.entry(user_id).or_default().clone()
    }

    /// The lock for work on `user_id`'s link `key`: the user's lock for key
    /// `""` (a service's only link), the link's own otherwise.
    pub fn link_lock(&self, user_id: Uuid, key: &str) -> Arc<Mutex<()>> {
        match key {
            "" => self.user_lock(user_id),
            key => self
                .link_locks
                .entry((user_id, key.to_owned()))
                .or_default()
                .clone(),
        }
    }

    /// The OAuth scope every token is issued with.
    pub fn scope(&self) -> &'static str {
        self.info.slug
    }
}

/// The state of a service's router: the framework's [`Core`], the service,
/// and its tools. Derefs to [`Core`].
pub struct AppState<S: Service> {
    pub core: Core,
    pub service: Arc<S>,
    pub(crate) registry: Arc<RwLock<Arc<Registry<S>>>>,
}

impl<S: Service> AppState<S> {
    pub(crate) fn new(core: Core, service: Arc<S>, registry: Registry<S>) -> Self {
        Self {
            core,
            service,
            registry: Arc::new(RwLock::new(Arc::new(registry))),
        }
    }

    /// The tools as they are now. A request works with one snapshot
    /// throughout, so replacing the tools never changes them under it.
    pub fn tools(&self) -> Arc<Registry<S>> {
        self.registry
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Serves `tools` from now on, e.g. after another MCP server changed
    /// the tools it bridges, and says what changed. Requests already under
    /// way finish with the tools they started with; a call waiting in the
    /// outbox whose tool changed needs the user to approve it again, and
    /// one whose tool is gone can no longer run.
    ///
    /// MCP clients see the new tools the next time they list them: the
    /// server is stateless, so it cannot tell them.
    pub fn replace_tools(&self, tools: Vec<Tool<S>>) -> Result<ToolsDiff, RegistryError> {
        let next = Registry::try_new(tools, self.features.outbox)?;
        let mut current = self
            .registry
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let diff = current.diff(&next);
        *current = Arc::new(next);
        Ok(diff)
    }

    /// Serves the tools [`Service::catalog`] lists now.
    pub async fn reload_tools(&self) -> anyhow::Result<ToolsDiff> {
        let tools = self.service.catalog(&self.core).await?;
        Ok(self.replace_tools(tools)?)
    }
}

impl<S: Service> Clone for AppState<S> {
    fn clone(&self) -> Self {
        Self {
            core: self.core.clone(),
            service: self.service.clone(),
            registry: self.registry.clone(),
        }
    }
}

impl<S: Service> Deref for AppState<S> {
    type Target = Core;

    fn deref(&self) -> &Core {
        &self.core
    }
}

impl<S: Service> FromRef<AppState<S>> for Core {
    fn from_ref(state: &AppState<S>) -> Self {
        state.core.clone()
    }
}
