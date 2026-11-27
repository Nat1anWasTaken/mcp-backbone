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
  a rejected credential, and logged with bounded, redacted arguments.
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
    // `routes` (the service's sign-in and API), `background`.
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
dashboard cookie. Store the credential with [`links::LinkStore::put`].

### Scopes

A service whose sessions can be limited (to some workspaces, some chats)
sets `Scope` to a type implementing [`Scope`], stored as JSON per session and
edited by the dashboard, and `Target` to what a request acts on. Request
types implement [`Targets`] (method `targets`); [`Service::check_target`] decides, and may look
things up upstream first. Tools that list things can get the scope with
[`ToolSpec::run_scoped`](mcp::ToolSpec::run_scoped) to filter what they return.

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
into `links`). [`testing::schema`] compares an adopted database with a fresh
one, so a test can prove they match.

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
