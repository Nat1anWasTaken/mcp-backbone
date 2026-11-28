# Changelog

Every release of the `mcp-backbone` crate and the
`@nat1an/mcp-backbone-dashboard` package, which share a version.

## [0.2.0] - 2026-11-28

### Features

- **breaking:** Bridge other MCP servers with tools defined by data, tool policies and keyed links
- **dashboard:** Edit per-tool actions, review changed tools in the outbox and list linked accounts

## [0.1.2] - 2026-11-28

## [0.1.1] - 2026-11-28

### Features

- Extract the mcp-backbone crate
- Add the dashboard package and a notes example
- Add sign-in attempts and upstream calls outside tool calls
- Guard the service's routes against CSRF too
- Let services parse tool arguments in their tests
- Export the dashboard's toast
- Add Sign in with GitHub behind the github-login feature
- Add Service::shutdown, run once the server stops
- Add a cargo-generate template for new services
- Add Service::start and Service::public_routes
- Return an attempt's expiry from auth::attempts::start
- **dashboard:** Widen nav icons, login slots and outbox asides

### Fixes

- Name the Targets method targets, so it doesn't shadow Call::target
- Keep links usable when renewing a credential fails for now
- Run every migration inside the adoption transaction
- Log file content in arguments by its length
- Make link re-links, loads and recoveries consistent
- **dashboard:** Follow $refs in tool schemas for the outbox editor

### Documentation

- Fix intra-doc links
- Say how a tool returns a literal JSON null
- Explain deploying an adopted port, routes' CSRF guard and renewals


