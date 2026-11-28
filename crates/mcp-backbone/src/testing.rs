//! Helpers for tests that drive a service's HTTP app against a database
//! from `#[sqlx::test(migrations = false)]`; call [`migrate()`] first.

use std::sync::Arc;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

use crate::{
    app::App,
    auth::{self, Profile},
    config::Config,
    crypto::{hash_token, random_token},
    migrate,
    service::Service,
    state::{AppState, Core},
};

pub const PUBLIC_URL: &str = "https://mcp.example.test";
/// The `Host` MCP requests must carry.
pub const HOST: &str = "mcp.example.test";

/// Runs the framework's migrations and then `service`'s on a test database.
pub async fn migrate(db: &PgPool, service: Option<&Migrator>) {
    migrate::run(db, service, None)
        .await
        .expect("migrating the test database");
}

/// The state of `app` on a migrated test database, served at [`PUBLIC_URL`].
pub async fn app_state<S: Service>(app: App<S>, db: PgPool) -> AppState<S> {
    let config = Arc::new(Config::for_tests(PUBLIC_URL));
    app.state(config, db).await.expect("building the state")
}

pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| {
            panic!(
                "JSON response body, got {}: {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn location(&self) -> &str {
        self.headers[header::LOCATION]
            .to_str()
            .expect("ASCII Location")
    }
}

pub async fn send(app: &Router, request: Request<Body>) -> Response {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible router");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("readable body")
        .to_vec();
    Response {
        status,
        headers,
        body,
    }
}

/// Serves `app` on a loopback port; returns its base URL.
pub async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{addr}")
}

/// A signed-in dashboard user `user{n}`; returns its ID and the `Cookie`
/// header value.
pub async fn sign_in(core: &Core, n: i64) -> (Uuid, String) {
    let mut profile = Profile::new(format!("subject-{n}"));
    profile.login = Some(format!("user{n}"));
    profile.name = Some(format!("User {n}"));
    sign_in_as(core, &profile).await
}

/// Signs `profile` in; returns its ID and the `Cookie` header value.
pub async fn sign_in_as(core: &Core, profile: &Profile) -> (Uuid, String) {
    let user_id = auth::upsert_user(&core.db, profile)
        .await
        .expect("insert user");
    let cookie = auth::start_session(core, user_id)
        .await
        .expect("start session");
    (user_id, format!("{}={}", cookie.name(), cookie.value()))
}

/// An agent session for `user_id`, with a freshly inserted public client.
pub async fn agent_session(core: &Core, user_id: Uuid) -> Uuid {
    let client_id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO oauth_clients (client_id, client_name, redirect_uris, grant_types, source)
         VALUES ($1, 'Test Agent', ARRAY['https://agent.example/cb'], ARRAY['authorization_code'], 'dcr')",
    )
    .bind(&client_id)
    .execute(&core.db)
    .await
    .expect("insert client");
    sqlx::query_scalar(
        "INSERT INTO agent_sessions (user_id, client_id, name) VALUES ($1, $2, 'Test Agent')
         RETURNING id",
    )
    .bind(user_id)
    .bind(&client_id)
    .fetch_one(&core.db)
    .await
    .expect("insert agent session")
}

/// A live access token for the agent session `session_id`.
pub async fn access_token(core: &Core, session_id: Uuid) -> String {
    let token = random_token();
    sqlx::query(
        "INSERT INTO oauth_access_tokens (token_hash, agent_session_id, family_id, scope,
                                          expires_at)
         VALUES ($1, $2, gen_random_uuid(), $3, now() + interval '1 hour')",
    )
    .bind(hash_token(&token))
    .bind(session_id)
    .bind(core.scope())
    .execute(&core.db)
    .await
    .expect("insert access token");
    token
}

/// A JSON request from the dashboard, as the browser would send it.
pub fn dashboard_request(
    method: Method,
    uri: &str,
    cookie: &str,
    body: Option<&Value>,
) -> Request<Body> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, cookie)
        .header(header::ORIGIN, PUBLIC_URL);
    match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("valid request")
}

/// A JSON-RPC request to `/mcp` with `token`.
pub fn mcp_request(token: &str, method: &str, params: Value) -> Request<Body> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    Request::post("/mcp")
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(body.to_string()))
        .expect("valid request")
}

/// A database of its own next to the test's, for comparing two schemas.
pub struct TempDatabase {
    pub pool: PgPool,
    name: String,
    admin: PgPool,
}

impl TempDatabase {
    pub async fn new(admin: &PgPool) -> Self {
        let name = format!("tmp_{}", Uuid::new_v4().simple());
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(admin)
            .await
            .expect("create a temporary database");
        let options = admin.connect_options().as_ref().clone().database(&name);
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await
            .expect("connect to the temporary database");
        Self {
            pool,
            name,
            admin: admin.clone(),
        }
    }

    pub async fn drop(self) {
        self.pool.close().await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE {} WITH (FORCE)",
            self.name
        )))
        .execute(&self.admin)
        .await
        .expect("drop the temporary database");
    }
}

/// The database's schema as comparable lines: columns, constraints and
/// indexes of every table but the migration bookkeeping, sorted. Column
/// order is left out.
pub async fn schema(db: &PgPool) -> Vec<String> {
    let mut lines: Vec<String> = sqlx::query_scalar(
        "SELECT format('column %s.%s %s %s default %s', table_name, column_name, data_type,
                       CASE WHEN is_nullable = 'YES' THEN 'null' ELSE 'not null' END,
                       coalesce(column_default, '-'))
         FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name NOT LIKE '\\_%'
         UNION ALL
         SELECT format('constraint %s.%s %s', c.conrelid::regclass, c.conname,
                       pg_get_constraintdef(c.oid))
         FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace
         WHERE n.nspname = 'public' AND c.conrelid::regclass::text NOT LIKE '\\_%'
         UNION ALL
         SELECT format('index %s', indexdef) FROM pg_indexes
         WHERE schemaname = 'public' AND tablename NOT LIKE '\\_%'",
    )
    .fetch_all(db)
    .await
    .expect("read the schema");
    lines.sort();
    lines
}

#[cfg(test)]
pub use self::notes::{TestService, raw_tool, state, state_on, test_app, test_tools};

/// A service for the framework's own tests: notes in folders, kept in
/// memory, as an upstream account would keep them.
#[cfg(test)]
pub(crate) mod notes {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::{
        Access, Failure, Info, Linked, Refusal, Scope, Stop,
        links::{LinkStore, NewLink, token_hash},
        mcp::{Decision, Effect, NoArgs, RawRequest, Targets, Tool},
        service::CallContext,
    };

    pub static INFO: Info = Info {
        slug: "notes",
        name: "Notes",
        version: "0.0.0",
        icon: None,
        cookie_prefix: None,
        instructions: "These tools act as the user's notes account.",
        allowlist_env: &[],
        max_request_bytes: Info::DEFAULT_MAX_REQUEST_BYTES,
    };

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Note {
        pub id: u64,
        pub folder: String,
        pub text: String,
    }

    /// The upstream service: notes, and the one token it currently accepts.
    #[derive(Default)]
    pub struct Upstream {
        pub notes: BTreeMap<u64, Note>,
        pub accepted_token: Option<String>,
        pub refreshes: usize,
        /// Refreshing fails, as when the token endpoint is down.
        pub refresh_fails: bool,
        /// Every token is rejected, even a freshly renewed one.
        pub rejects_everything: bool,
        /// What [`Service::account`] says when the account can't be reached.
        pub unavailable: Option<String>,
        /// How many operations reached the upstream service, accepted or not.
        pub requests: usize,
        /// Whether [`Service::start`] ran.
        pub started: bool,
        /// What [`Service::decide`] says instead of the session's
        /// permissions, for calls that act on this folder.
        pub decide_for_folder: Option<(String, Decision)>,
    }

    #[derive(Clone, Default)]
    pub struct TestService {
        pub upstream: Arc<Mutex<Upstream>>,
    }

    pub struct Account {
        token: String,
        upstream: Arc<Mutex<Upstream>>,
    }

    #[derive(Debug, thiserror::Error)]
    pub enum Error {
        #[error("the token was rejected")]
        Unauthorized,
        #[error("no note {0}")]
        NotFound(u64),
        #[error("the folder is locked")]
        Locked,
    }

    impl Account {
        /// How many notes there are.
        pub async fn count(&self) -> Result<usize, Error> {
            self.with(|upstream| Ok(upstream.notes.len()))
        }

        fn with<T>(&self, f: impl FnOnce(&mut Upstream) -> Result<T, Error>) -> Result<T, Error> {
            let mut upstream = self.upstream.lock().unwrap();
            upstream.requests += 1;
            if upstream.rejects_everything
                || upstream.accepted_token.as_deref() != Some(&self.token)
            {
                return Err(Error::Unauthorized);
            }
            f(&mut upstream)
        }
    }

    /// Which folders a session may touch.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Folders {
        /// `None`: every folder.
        #[serde(default)]
        pub only: Option<Vec<String>>,
    }

    impl Scope for Folders {
        fn validate(&self) -> Result<(), String> {
            match &self.only {
                Some(only) if only.iter().any(String::is_empty) => {
                    Err("folder names may not be empty".into())
                }
                _ => Ok(()),
            }
        }

        fn is_restricted(&self) -> bool {
            self.only.is_some()
        }
    }

    impl Folders {
        fn allows(&self, folder: &str) -> bool {
            self.only
                .as_ref()
                .is_none_or(|only| only.iter().any(|f| f == folder))
        }
    }

    /// What a request acts on: a folder, a note (whose folder takes a
    /// lookup), or neither.
    pub enum Target {
        None,
        Folder(String),
        Note(u64),
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    pub struct GetNote {
        pub id: u64,
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    pub struct CreateNote {
        pub folder: String,
        pub text: String,
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    pub struct DeleteNote {
        pub id: u64,
    }

    #[derive(Serialize, Deserialize, JsonSchema)]
    pub struct ListNotes {}

    impl Targets<Target> for GetNote {
        fn targets(&self) -> Target {
            Target::Note(self.id)
        }
    }
    impl Targets<Target> for DeleteNote {
        fn targets(&self) -> Target {
            Target::Note(self.id)
        }
    }
    impl Targets<Target> for CreateNote {
        fn targets(&self) -> Target {
            Target::Folder(self.folder.clone())
        }
    }
    impl Targets<Target> for ListNotes {
        fn targets(&self) -> Target {
            Target::None
        }
    }
    impl Targets<Target> for NoArgs {
        fn targets(&self) -> Target {
            Target::None
        }
    }

    pub fn test_tools() -> Vec<Tool<TestService>> {
        vec![
            Tool::new("list_notes", Effect::Read, "List notes", "Lists notes.")
                .group("notes")
                .run_scoped(
                    |account: Account, _: ListNotes, scope: Folders| async move {
                        account.with(|upstream| {
                            Ok(upstream
                                .notes
                                .values()
                                .filter(|note| scope.allows(&note.folder))
                                .cloned()
                                .collect::<Vec<_>>())
                        })
                    },
                ),
            Tool::new("get_note", Effect::Read, "Get a note", "Returns a note.")
                .group("notes")
                .run(|account: Account, request: GetNote| async move {
                    account.with(|upstream| {
                        upstream
                            .notes
                            .get(&request.id)
                            .cloned()
                            .ok_or(Error::NotFound(request.id))
                    })
                }),
            Tool::new(
                "create_note",
                Effect::Additive,
                "Create a note",
                "Creates a note.",
            )
            .group("notes")
            .summary(&["folder"], &["text"])
            .run(|account: Account, request: CreateNote| async move {
                account.with(|upstream| {
                    if request.folder == "locked" {
                        return Err(Error::Locked);
                    }
                    let id = upstream.notes.keys().last().map_or(1, |id| id + 1);
                    let note = Note {
                        id,
                        folder: request.folder,
                        text: request.text,
                    };
                    upstream.notes.insert(id, note.clone());
                    Ok(note)
                })
            }),
            Tool::new(
                "delete_note",
                Effect::Destructive,
                "Delete a note",
                "Deletes a note.",
            )
            .run(|account: Account, request: DeleteNote| async move {
                account.with(|upstream| {
                    upstream
                        .notes
                        .remove(&request.id)
                        .map(|_| ())
                        .ok_or(Error::NotFound(request.id))
                })
            }),
            Tool::new("whoami", Effect::Read, "Who am I", "Says who the user is.")
                .run(|_: Account, _: NoArgs| async move { Ok::<_, Error>("you") }),
        ]
    }

    impl Service for TestService {
        type Account = Account;
        type Error = Error;
        type Scope = Folders;
        type Target = Target;

        fn info(&self) -> &'static Info {
            &INFO
        }

        fn tools(&self) -> Vec<Tool<Self>> {
            test_tools()
        }

        async fn account(&self, core: &Core, user_id: Uuid) -> anyhow::Result<Access<Account>> {
            if let Some(message) = self.upstream.lock().unwrap().unavailable.clone() {
                return Ok(Access::Unavailable(message));
            }
            let Some(link) = LinkStore::new(core).load(user_id).await? else {
                return Ok(Access::NotLinked);
            };
            if !link.is_usable() {
                return Ok(Access::NeedsRelink);
            }
            let token = link.secret(core, "access_token")?;
            Ok(Access::Ready(Linked::new(
                Account {
                    token,
                    upstream: self.upstream.clone(),
                },
                link.token_hash.clone(),
            )))
        }

        fn can_refresh(&self) -> bool {
            true
        }

        async fn refresh(
            &self,
            core: &Core,
            user_id: Uuid,
            stale_hash: Option<&str>,
        ) -> anyhow::Result<Option<Linked<Account>>> {
            let store = LinkStore::new(core);
            let Some(link) = store.load(user_id).await? else {
                return Ok(None);
            };
            if !link.has_secret("refresh_token") {
                return Ok(None);
            }
            let fresh = {
                let mut upstream = self.upstream.lock().unwrap();
                if upstream.refresh_fails {
                    anyhow::bail!("the token endpoint is down");
                }
                upstream.refreshes += 1;
                let fresh = format!("fresh-{}", upstream.refreshes);
                upstream.accepted_token = Some(fresh.clone());
                fresh
            };
            let renewed = NewLink {
                secrets: &[("access_token", &fresh)],
                token_hash: token_hash(&fresh),
                expires_at: None,
                metadata: json!({}),
            };
            store
                .replace(user_id, stale_hash.unwrap_or_default(), &renewed)
                .await?;
            Ok(Some(Linked::new(
                Account {
                    token: fresh.clone(),
                    upstream: self.upstream.clone(),
                },
                token_hash(&fresh),
            )))
        }

        fn routes(&self) -> Router<AppState<Self>> {
            Router::new().route(
                "/api/notes/ping",
                axum::routing::post(|| async { "guarded" }),
            )
        }

        fn public_routes(&self) -> Router<AppState<Self>> {
            Router::new().route(
                "/hooks/notes",
                axum::routing::post(|body: String| async move { format!("got {body}") }),
            )
        }

        async fn start(&self, core: &Core) -> anyhow::Result<()> {
            // The database is there to use.
            sqlx::query("SELECT 1").execute(&core.db).await?;
            self.upstream.lock().unwrap().started = true;
            Ok(())
        }

        async fn decide(
            &self,
            _: &Core,
            _: &CallContext<'_, Self>,
            target: &Target,
            default: Decision,
        ) -> Decision {
            let upstream = self.upstream.lock().unwrap();
            match (&upstream.decide_for_folder, target) {
                (Some((folder, decision)), Target::Folder(target)) if folder == target => {
                    decision.clone()
                }
                _ => default,
            }
        }

        fn classify(&self, error: &Error) -> Failure {
            match error {
                Error::Unauthorized => Failure::Unauthorized,
                Error::Locked => Failure::Denied("The folder is locked upstream.".into()),
                Error::NotFound(_) => Failure::Other,
            }
        }

        async fn check_target(
            &self,
            account: &Account,
            scope: &Folders,
            target: Target,
        ) -> Result<(), Refusal<Error>> {
            let folder = match target {
                Target::None => return Ok(()),
                Target::Folder(folder) => folder,
                Target::Note(id) => account
                    .with(|upstream| {
                        upstream
                            .notes
                            .get(&id)
                            .map(|note| note.folder.clone())
                            .ok_or(Error::NotFound(id))
                    })
                    .map_err(Refusal::Upstream)?,
            };
            match scope.allows(&folder) {
                true => Ok(()),
                false => Err(Stop::denied(format!(
                    "This connection may not access the folder {folder}."
                ))
                .into()),
            }
        }
    }

    /// A tool defined by data, as a bridge to another MCP server would
    /// register it: it says what it was called with, and fails as told.
    pub fn raw_tool(
        name: &str,
        annotations: Option<rmcp::model::ToolAnnotations>,
    ) -> Tool<TestService> {
        let schema = json!({
            "type": "object",
            "properties": { "folder": { "type": "string" }, "fail": { "type": "boolean" } },
            "additionalProperties": {}
        });
        let mut definition = rmcp::model::Tool::new(
            name.to_owned(),
            format!("Upstream {name}."),
            Arc::new(schema.as_object().unwrap().clone()),
        );
        let effect = Effect::from_annotations(annotations.as_ref());
        definition.annotations = annotations;
        Tool::raw(definition, effect, |_, arguments| {
            match arguments.get("folder").and_then(|folder| folder.as_str()) {
                Some(folder) => Target::Folder(folder.to_owned()),
                None => Target::None,
            }
        })
        .run(
            |account: Account, request: RawRequest, _: Folders| async move {
                let count = account.count().await?;
                let said = format!(
                    "{} called with {}",
                    request.tool.name,
                    Value::Object(request.arguments.clone())
                );
                Ok(crate::Output::Result(match request.arguments.get("fail") {
                    Some(Value::Bool(true)) => {
                        rmcp::model::CallToolResult::error(vec![rmcp::model::ContentBlock::text(
                            format!("upstream refused: {said}"),
                        )])
                    }
                    _ => {
                        rmcp::model::CallToolResult::success(vec![rmcp::model::ContentBlock::text(
                            format!("{said} ({count} notes)"),
                        )])
                    }
                }))
            },
        )
    }

    impl TestService {
        /// Links `user_id` with token `token` (and a refresh token if
        /// `refreshable`), and makes the upstream accept it.
        pub async fn link(&self, core: &Core, user_id: Uuid, token: &str, refreshable: bool) {
            self.upstream.lock().unwrap().accepted_token = Some(token.to_owned());
            let mut secrets = vec![("access_token", token)];
            if refreshable {
                secrets.push(("refresh_token", "refresh"));
            }
            LinkStore::new(core)
                .put(
                    user_id,
                    &NewLink {
                        secrets: &secrets,
                        token_hash: token_hash(token),
                        expires_at: None,
                        metadata: json!({ "linked_by": "test" }),
                    },
                )
                .await
                .expect("store the link");
        }

        pub fn add_note(&self, folder: &str, text: &str) -> u64 {
            let mut upstream = self.upstream.lock().unwrap();
            let id = upstream.notes.keys().last().map_or(1, |id| id + 1);
            upstream.notes.insert(
                id,
                Note {
                    id,
                    folder: folder.into(),
                    text: text.into(),
                },
            );
            id
        }

        /// Makes the upstream reject every token until the next refresh.
        pub fn revoke_token(&self) {
            self.upstream.lock().unwrap().accepted_token = None;
        }

        /// Makes refreshing fail (as when the token endpoint is down) or
        /// work again.
        pub fn fail_refreshes(&self, fail: bool) {
            self.upstream.lock().unwrap().refresh_fails = fail;
        }
    }

    /// A migrated test app of [`TestService`], outbox and all.
    pub async fn test_app(db: PgPool) -> (AppState<TestService>, Router) {
        super::migrate(&db, None).await;
        let state = super::app_state(App::new(TestService::default()).outbox(true), db).await;
        let router = crate::router(state.clone());
        (state, router)
    }

    /// The state of [`TestService`] on `db`, which must already be migrated.
    pub async fn state_on(db: PgPool) -> AppState<TestService> {
        app_state(App::new(TestService::default()).outbox(true), db).await
    }

    /// Like [`state_on`] for tests that only need the [`Core`]; blocks on a
    /// runtime the test already has.
    pub fn state(db: PgPool) -> AppState<TestService> {
        let config = Arc::new(Config::for_tests(PUBLIC_URL));
        let service = TestService::default();
        let info = <TestService as Service>::info(&service);
        let features = crate::state::Features {
            outbox: true,
            push: false,
        };
        AppState::new(
            Core::new(config, info, db, features),
            Arc::new(service),
            crate::mcp::Registry::new(test_tools(), true),
        )
    }
}
