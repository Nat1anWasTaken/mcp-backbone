# mcp-backbone

The backbone of a remote [MCP](https://modelcontextprotocol.io) server that
acts as a user's account somewhere else: a HackMD workspace, a Spotify
account, a Telegram account, a Moodle site. A service brings its upstream
client and its tools; the framework brings everything around them:

- **OAuth 2.1 for MCP clients**: discovery metadata (RFC 8414 / RFC 9728),
  dynamic client registration and Client ID Metadata Documents,
  `private_key_jwt` client authentication, PKCE, rotating refresh tokens with
  reuse detection, revocation, and the bearer middleware on `/mcp`.
- **A permission dashboard API**: dashboard sign-in sessions and an allowlist,
  connected agents ("sessions") with per-session `enabled`, `read_only`,
  allowed tools and a service-defined scope, and a consent screen.
- **The tool pipeline**: every `tools/call` is checked against the session's
  permissions (re-read on every call), its scope checked, run detached so a
  disconnecting client can't leave it half done, retried once after renewing
  a rejected credential (unless the tool is `Effect::Additive`), and logged
  with bounded, redacted arguments.
- **The outbox** (optional): sessions can send their write calls to the user
  for approval. The user reviews, edits and approves or discards them in the
  dashboard; agents get `check_outbox` and `discard_outbox`. With Web Push,
  the user's devices are notified.
- **Linked accounts**: credentials stored AES-256-GCM sealed, with the link's
  health (`ok`, `renewing`, `needs_relink`).
- **Migrations**, including adopting a database a service created before it
  used the framework.

The dashboard itself is the npm package
[`@nat1an/mcp-backbone-dashboard`](https://www.npmjs.com/package/@nat1an/mcp-backbone-dashboard),
released with the same version.

## A service

```rust,ignore
use mcp_backbone::{Access, AppState, Core, Effect, Info, Linked, NoScope, Service, Tool};

static INFO: Info = Info {
    slug: "notes",                 // OAuth scope, MCP server name, cookie prefix
    name: "Notes",                 // what people call the upstream product
    version: env!("CARGO_PKG_VERSION"),
    icon: Some("/notes.png"),      // served by the dashboard
    cookie_prefix: None,
    instructions: "These tools act as the user's notes. Use them only as the user asks.",
    allowlist_env: &[],
    max_request_bytes: Info::DEFAULT_MAX_REQUEST_BYTES,
};

impl Service for Notes {
    type Account = notes::Account;   // the upstream client, for one user
    type Error = notes::Error;       // its errors; Display is what agents read
    type Scope = NoScope;            // or e.g. which workspaces a session may touch
    type Target = ();                // what a request acts on, checked against the scope

    fn info(&self) -> &'static Info { &INFO }

    fn tools(&self) -> Vec<Tool<Self>> {
        vec![
            Tool::new("get_note", Effect::Read, "Get a note", "Returns a note by ID.")
                .run(|account: notes::Account, request: GetNote| async move {
                    account.get_note(&request).await
                }),
            Tool::new("delete_note", Effect::Destructive, "Delete a note", "Deletes a note.")
                .summary(&["id"], &[])
                .run(|account: notes::Account, request: DeleteNote| async move {
                    account.delete_note(&request).await
                }),
        ]
    }

    async fn account(&self, core: &Core, user_id: uuid::Uuid) -> anyhow::Result<Access<Self::Account>> {
        // Usually: load the link with `links::LinkStore` and open its secret.
        todo!()
    }

    // Optional: `refresh`, `classify`, `check_target`, `link_status`,
    // `routes` (the service's sign-in and API), `public_routes`, `start`,
    // `background`, `shutdown`.
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    mcp_backbone::App::new(Notes::new())
        .outbox(true)
        .push(true)
        .migrations(&MIGRATOR)
        .serve()
        .await
}
```

Tool requests are plain `Deserialize + Serialize + JsonSchema` types; their
doc comments become the tools' input schemas. A tool's `Effect` decides its
MCP annotations and whether read-only sessions and the outbox apply to it.
Results are anything `Serialize` (sent as JSON, and as `structuredContent`
for objects), or an [`Output`].

`examples/notes` in the repository is a complete service in one file.

### Sign-in

The framework does not know how users prove who they are. A service's route
checks that with its upstream service (a pasted token, an OAuth redirect, a
multi-step login), then calls [`auth::sign_in`] with an [`auth::Profile`],
which applies the allowlist, creates or updates the user and sets the
dashboard cookie. Store the credential with [`links::LinkStore::put`]
(or [`links::LinkStore::put_keeping`] to keep secrets the re-link doesn't
supply again).

### Routes and CSRF

[`Service::routes`] are mounted with the framework's CSRF guard, like its
own dashboard API: a request that changes something (`POST`, `PUT`,
`PATCH`, `DELETE`) is refused with `403` when its `Origin` is another
site's, and with `400` when it has a body that is not `application/json`.
The dashboard's own requests pass; a plain HTML form post does not.

A route that must accept requests from elsewhere, such as an upstream
webhook or a form-posted OAuth callback, goes in [`Service::public_routes`],
which is mounted without the guard. Such a route authenticates requests
itself (a signature, a single-use `state` from [`auth::attempts`]) and must
not act on the dashboard cookie alone.

### Credentials

When the upstream service rejects a credential ([`Failure::Unauthorized`]),
[`Service::refresh`] renews it once: the call runs again with the fresh one
if its tool is not [`Effect::Additive`] (a call that may have partly
happened is not repeated; the agent is told to check). `Ok(None)` from
`refresh`, or a second rejection, flags the link `needs_relink`; an `Err`
ends the call with a transient error and leaves the link alone. Hold
[`links::LinkStore::lock`] while renewing, so concurrent calls renew once.
[`Access::Unavailable`] tells the agent why the account can't be reached
right now.

### Scopes

A service whose sessions can be limited (to some workspaces, some chats)
sets `Scope` to a type implementing [`Scope`], stored as JSON per session and
edited by the dashboard, and `Target` to what a request acts on. Request
types implement [`Targets`] (method `targets`); [`Service::check_target`] decides, and may look
things up upstream first. Tools that list things can get the scope with
[`ToolSpec::run_scoped`](mcp::ToolSpec::run_scoped) to filter what they return.

### Tool actions

A session's tool policy ([`ToolPolicy`]) gives each tool an action
([`ToolAction`]): `allow` runs its calls, `outbox` queues them for the
user's approval, and `deny` hides the tool and refuses its calls. The policy
sets an action for each class of tool ([`ToolClass`]: read, write,
destructive), and the user may set a different one for single tools. Tools
the policy doesn't name, including tools the service adds later, get their
class's action. Sessions without a policy keep `allowed_tools` and
`use_outbox`. `read_only` and `enabled` cap every policy.
[`Service::default_tool_policy`] sets the policy for new sessions.

[`Service::decide`] has the last word on each call, given what the
session's permissions decided and what the call acts on. It may run, queue
or deny the call, but it can't lift `read_only` or a disabled session.
[`Service::list_tools`] shapes what `tools/list` serves each session. It
may, for example, add the accounts the session may act on to a tool's
schema.

### Tools defined by data

A service whose tools are only known at run time, such as a bridge to
another MCP server, builds them with [`Tool::raw`] from an MCP definition,
served as it is. [`Effect::from_annotations`] reads the tool's effect from
its annotations, and treats a tool without annotations as destructive. A
raw tool's `run` gets the arguments as JSON and may return a whole result
with [`Output::Result`]; an `isError` result is logged as an error.

[`Service::catalog`] lists the tools when the server starts.
[`AppState::replace_tools`] (or [`AppState::reload_tools`]) swaps them while
it runs. Requests under way finish with the tools they started with, and
MCP clients see the change the next time they list tools. A call waiting in
the outbox keeps a snapshot of its tool. If the tool's definition changes,
the user must approve the call again after reviewing it
(`acknowledge_changes`). If the tool is removed, the call can only be
discarded.

### Several links per user

A service that links several upstream accounts per user, such as one per
workspace, keeps each under its own key with
[`links::LinkStore::keyed`]. Each keyed link has its own secrets, health
and renewal lock. [`Service::account_for`] picks the account for each call
from what the call acts on, and returns it with [`Linked::keyed`], so the
pipeline records health and renews ([`Service::refresh_link`]) that link
alone. [`AppState::call_for`] does the same for dashboard endpoints.
`GET /api/links` lists the user's links, and `DELETE /api/links/{key}`
disconnects one through [`Service::unlink`].

## Configuration

| Variable | |
| --- | --- |
| `PUBLIC_URL` | The server's origin, e.g. `https://notes-mcp.example.com` (required) |
| `DATABASE_URL` | Postgres (required) |
| `ENCRYPTION_KEY` | Base64 of 32 random bytes, for sealing secrets (required): `openssl rand -base64 32` |
| `BIND_ADDR` | Default `0.0.0.0:8080` |
| `WEB_DIST` | The built dashboard, default `web/dist` |
| `ALLOWED_USERS` | Comma-separated logins or emails allowed to sign in; empty allows anyone |
| `VAPID_SUBJECT` | For Web Push, default `PUBLIC_URL` |
| `RUST_LOG` | Default `info,mcp_backbone=debug` |

Services read their own settings with [`config::required`] and
[`config::optional`].

## Migrations

The framework's tables are tracked in `_mcp_backbone_migrations`, a
service's in `_service_migrations`: declare them with
[`service_migrator!`] and pass it to [`App::migrations`]. Both run at start.

A database a service created before it used the framework is adopted once,
in one transaction, by an [`migrate::Adoption`]: its `before` SQL reshapes
the tables the framework shares with it, the framework's baseline creates
what is missing, and its `after` SQL moves data in (e.g. a legacy link table
into `links`). The framework's and the service's migrations after their
baselines run in the same transaction, so a failure leaves the legacy
database as it was. [`testing::schema`] compares an adopted database with a
fresh one, so a test can prove they match.

### Deploying a port / adopting a database

1. Take a `pg_dump` of the database first. There is no automatic rollback:
   to go back to the old release, restore the dump.
2. Stop the old container before starting the new image. Once the schema
   is adopted the old release no longer works against it, and two
   instances must not run side by side.
3. Start the new image. Adoption runs once, at start, in one transaction:
   either the database is adopted and fully migrated, or it is left as it
   was and the server does not start (fix the cause and start again).

## Features

- `push` (default): Web Push notifications about calls waiting in the outbox.
- `github-login`: "Sign in with GitHub" (`auth::github`), for services whose
  dashboard identity is not the upstream account.
- `testing`: [`testing`] helpers for a service's own tests.

## Testing

Tests use `#[sqlx::test(migrations = false)]` and
[`testing::migrate`](testing::migrate) with the service's migrator; the
helpers sign users in, create agent sessions and access tokens, and send
dashboard and MCP requests to the app.

## License

MIT
