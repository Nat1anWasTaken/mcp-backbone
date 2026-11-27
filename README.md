# mcp-backbone

The shared backbone of remote MCP servers that act as a user's account
elsewhere (HackMD, Spotify, Telegram, Moodle, …), published as two packages
that are released together with the same version:

| | |
| --- | --- |
| [`mcp-backbone`](crates/mcp-backbone) on crates.io | The server: OAuth 2.1 for MCP clients, dashboard sessions, the tool pipeline and permission policy, the call log, the approval outbox, Web Push, linked accounts and migrations. A service implements one trait. |
| [`@nat1an/mcp-backbone-dashboard`](packages/dashboard) on npm | The dashboard: sign-in shell, connected agents and their permissions, the outbox, the activity log and notifications, configured with the service's name, sign-in and extra pages. |

Fixing a bug here fixes it in every service with a dependency update;
[Renovate](#keeping-services-up-to-date) opens and merges those for you.

## Try it

[`examples/notes`](examples/notes) is a complete service in one file. With
Postgres running:

```sh
pnpm install && pnpm --filter ./packages/dashboard build
pnpm --filter notes-mcp-web build
DATABASE_URL=postgres://… PUBLIC_URL=http://localhost:8080 \
  ENCRYPTION_KEY=$(openssl rand -base64 32) WEB_DIST=examples/notes/web/dist \
  cargo run -p notes-mcp
```

Open http://localhost:8080, sign in with any name, and add
`http://localhost:8080/mcp` to an MCP client (`claude mcp add --transport
http notes http://localhost:8080/mcp`).

## A new service

```sh
cargo generate Nat1anWasTaken/mcp-backbone templates/service --name notion-mcp
```

asks for the product's name and slug and writes a working service: a Rust
crate with a `Service` impl to fill in (the upstream account, the sign-in,
the tools; see the [crate docs](crates/mcp-backbone/README.md)), a `web/`
dashboard on the package (see the [package docs](packages/dashboard/README.md)),
a Dockerfile, Compose files for development and Dokploy, CI and Renovate.

## Deploying a port / adopting a database

A service that existed before it used mcp-backbone adopts its database
once, when the new release first starts (see
[Migrations](crates/mcp-backbone/README.md#migrations)):

1. Take a `pg_dump` first. There is no automatic rollback; to go back to
   the old release, restore the dump.
2. Stop the old container before starting the new image: an old instance
   breaks once the schema is adopted.
3. Start the new image. Adoption runs once, in one transaction: the
   database is either adopted and fully migrated or left as it was.

## Development

```sh
# Tests need a Postgres they can create databases in.
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres
cargo test --workspace --all-features
pnpm install && pnpm -r build && pnpm -r lint
./scripts/e2e.sh   # after building notes-mcp and its web app
```

## Releasing

Run **Actions → Release → Run workflow**, pick `patch`, `minor` or `major`
(and optionally a prerelease id such as `rc`). The workflow runs CI, bumps the
crate and the package to the same version, updates `CHANGELOG.md` from the
conventional commits, tags, publishes to crates.io and npm, and creates the
GitHub release.

Publishing uses trusted publishing (OIDC). The first release has no package
to configure it on yet, so it uses tokens:

1. Add `CARGO_REGISTRY_TOKEN` (crates.io, scope `publish-new`) and
   `NPM_TOKEN` (npm, an automation or granular token) as secrets of the
   `release` environment.
2. Run the workflow with `current` to release `0.1.0`.
3. Configure trusted publishing for this repository, workflow `release.yml`
   and environment `release`, on both crates.io (crate settings) and npm
   (package settings), then delete both secrets.

## Keeping services up to date

Each service's `renovate.json`:

```json
{ "extends": ["config:recommended", "github>Nat1anWasTaken/mcp-backbone"] }
```

That groups the crate and the package into one pull request and merges it
once the service's CI passes: patch releases always, minor ones from 1.0 on.

## License

MIT
