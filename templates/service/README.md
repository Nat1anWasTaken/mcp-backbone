# {{project-name}}

An MCP server that lets AI agents use your {{service_name}} account, with a
dashboard where you approve agents, set their permissions, review their
outbox and read what they did. Built on
[mcp-backbone](https://github.com/Nat1anWasTaken/mcp-backbone).

- `src/service.rs`: the service. Replace the placeholder `Account`, sign-in
  and tools.
- `web/`: the dashboard, from `@nat1an/mcp-backbone-dashboard`.
- `migrations/`: tables of this service's own.

## Development

```sh
docker compose -f docker-compose.dev.yml up -d
cp .env.example .env   # set ENCRYPTION_KEY
cargo run              # the server, on :8080
cd web && pnpm install && pnpm dev   # the dashboard, on :5173
```

Open http://localhost:5173 and add `http://localhost:5173/mcp` to an MCP
client.

The first `cargo run` and `pnpm install` write `Cargo.lock` and
`web/pnpm-lock.yaml`. Commit both: the Dockerfile and CI build from them
(`--locked`, `--frozen-lockfile`).

## Deployment

`docker-compose.yml` runs the server with Postgres (e.g. on Dokploy); set
`PUBLIC_URL`, `ENCRYPTION_KEY` and `POSTGRES_PASSWORD`.
