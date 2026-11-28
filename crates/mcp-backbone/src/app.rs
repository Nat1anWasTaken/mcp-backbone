//! Assembling and serving a service.

use std::sync::Arc;

use anyhow::Context;
use axum::{Router, middleware, routing::get};
use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

use crate::{
    api, auth,
    config::Config,
    mcp::{self, Registry},
    migrate::{self, Adoption},
    oauth,
    service::Service,
    state::{AppState, Core, Features},
    web,
};

/// A service, ready to be configured and served.
///
/// ```ignore
/// mcp_backbone::App::new(MyService::new())
///     .outbox(true)
///     .migrations(&MIGRATOR)
///     .serve()
///     .await
/// ```
#[must_use]
pub struct App<S> {
    service: S,
    features: Features,
    migrator: Option<&'static Migrator>,
    adoption: Option<&'static Adoption>,
}

impl<S: Service> App<S> {
    pub fn new(service: S) -> Self {
        Self {
            service,
            features: Features::default(),
            migrator: None,
            adoption: None,
        }
    }

    /// Lets users send each session's write calls to their outbox for
    /// approval, and adds `check_outbox` and `discard_outbox`.
    pub fn outbox(mut self, enabled: bool) -> Self {
        self.features.outbox = enabled;
        self
    }

    /// Lets the dashboard subscribe to Web Push notifications about calls
    /// waiting in the outbox. Needs the `push` feature and the outbox.
    #[cfg(feature = "push")]
    pub fn push(mut self, enabled: bool) -> Self {
        self.features.push = enabled;
        self
    }

    /// The service's own migrations; see [`crate::service_migrator!`].
    pub fn migrations(mut self, migrator: &'static Migrator) -> Self {
        self.migrator = Some(migrator);
        self
    }

    /// How to adopt a database the service created before it used the framework.
    pub fn adopt(mut self, adoption: &'static Adoption) -> Self {
        self.adoption = Some(adoption);
        self
    }

    /// Connects to the database in `config` and brings it up to date.
    pub async fn connect(self, config: Config) -> anyhow::Result<AppState<S>> {
        let db = PgPoolOptions::new()
            .max_connections(10)
            .connect(&config.database_url)
            .await
            .context("connecting to Postgres")?;
        self.with_pool(Arc::new(config), db).await
    }

    /// Builds the state on an existing pool, bringing its database up to date.
    pub async fn with_pool(self, config: Arc<Config>, db: PgPool) -> anyhow::Result<AppState<S>> {
        migrate::run(&db, self.migrator, self.adoption).await?;
        mcp::log::settle_interrupted(&db).await?;
        self.state(config, db).await
    }

    /// The state, without touching the database's schema. Runs
    /// [`Service::start`].
    pub(crate) async fn state(
        self,
        config: Arc<Config>,
        db: PgPool,
    ) -> anyhow::Result<AppState<S>> {
        let mut features = self.features;
        features.push &= features.outbox;
        let info = self.service.info();
        #[allow(unused_mut)]
        let mut core = Core::new(config, info, db, features);
        core.default_tool_policy = self.service.default_tool_policy().map(Arc::new);
        #[cfg(feature = "push")]
        if features.push {
            core.push = Some(crate::push::Push::load(&core.db, &core.config).await?);
        }
        self.service
            .start(&core)
            .await
            .context("starting the service")?;
        let tools = self
            .service
            .catalog(&core)
            .await
            .context("listing the service's tools")?;
        let registry = Registry::try_new(tools, features.outbox)?;
        Ok(AppState::new(core, Arc::new(self.service), registry))
    }

    /// Reads the configuration from the environment (and `.env`), connects,
    /// and serves until SIGINT or SIGTERM.
    pub async fn serve(self) -> anyhow::Result<()> {
        dotenvy::dotenv().ok();
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "info,mcp_backbone=debug".into()),
            )
            .try_init();
        let config = Config::from_env(self.service.info())?;
        let state = self.connect(config).await?;
        start_background(&state);
        let config = state.config.clone();
        let service = state.service.clone();
        let app = router(state);
        let listener = TcpListener::bind(config.bind_addr).await?;
        tracing::info!(addr = %config.bind_addr, url = %config.public_url, "listening");
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;
        service.shutdown().await;
        Ok(())
    }
}

/// Starts the framework's periodic work and the service's background tasks.
pub fn start_background<S: Service>(state: &AppState<S>) {
    oauth::spawn_cleanup(state.db.clone());
    if state.features.outbox {
        mcp::outbox::spawn_sweeper(state.db.clone());
    }
    state.service.background(state);
}

/// The whole HTTP app: health check, sign-out, OAuth, the dashboard API, the
/// MCP endpoint, the service's routes and the dashboard's static files.
pub fn router<S: Service>(state: AppState<S>) -> Router {
    let core = state.core.clone();
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(auth::router(core.clone()).with_state(core.clone()))
        .merge(oauth::router().with_state(core.clone()))
        .nest("/api", api::router(&state))
        // The service's routes get the same CSRF defence as the framework's.
        .merge(state.service.routes().layer(middleware::from_fn_with_state(
            core.clone(),
            auth::csrf_guard,
        )))
        .merge(state.service.public_routes())
        .route("/api/{*rest}", axum::routing::any(api::not_found))
        .merge(mcp::router(state.clone()))
        .fallback_service(web::service(&core.config.web_dist))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn shutdown_signal() {
    let ctrl_c = async { tokio::signal::ctrl_c().await.ok() };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
