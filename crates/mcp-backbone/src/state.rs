use std::{ops::Deref, sync::Arc};

use axum::extract::FromRef;
use dashmap::DashMap;
use sqlx::PgPool;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    config::Config,
    mcp::Registry,
    oauth::ClientAssertions,
    service::{Info, Service},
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
            client_assertions: Default::default(),
            #[cfg(feature = "push")]
            push: None,
        }
    }

    /// The lock for `user_id`'s exclusive work.
    pub fn user_lock(&self, user_id: Uuid) -> Arc<Mutex<()>> {
        self.user_locks.entry(user_id).or_default().clone()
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
    pub(crate) registry: Arc<Registry<S>>,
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
