-- mcp-backbone core schema. Applied by the framework's own migrator (table
-- `_mcp_backbone_migrations`); services keep their tables in theirs.
--
-- Every statement is IF NOT EXISTS: adopting a database a service created
-- before it used the framework runs this over the tables that service
-- already reshaped, to create the rest.

-- Dashboard users. `subject` is the identity's stable ID at its provider
-- (the upstream account, or e.g. GitHub); `login` and `email` are what the
-- allowlist matches; `profile` holds whatever else the service shows.
CREATE TABLE IF NOT EXISTS users (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    subject       text NOT NULL UNIQUE,
    login         text,
    name          text,
    email         text,
    avatar_url    text,
    profile       jsonb NOT NULL DEFAULT '{}',
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_login_at timestamptz NOT NULL DEFAULT now()
);

-- Browser sessions for the dashboard. Only the SHA-256 of the cookie value is stored.
CREATE TABLE IF NOT EXISTS dashboard_sessions (
    token_hash bytea PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS dashboard_sessions_user_idx ON dashboard_sessions (user_id);

-- The user's link to their upstream account. `token_hash` identifies the
-- credential in use without decrypting it, so a stale failure never flags a
-- newer credential. `metadata` is the service's (e.g. granted scopes).
CREATE TABLE IF NOT EXISTS links (
    user_id    uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    status     text NOT NULL DEFAULT 'ok' CHECK (status IN ('ok', 'renewing', 'needs_relink')),
    token_hash text NOT NULL,
    expires_at timestamptz,
    last_ok_at timestamptz,
    last_error text,
    metadata   jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- The link's secrets by name (e.g. `access_token`, `refresh_token`),
-- AES-256-GCM sealed (nonce || ciphertext) with the user ID as associated data.
CREATE TABLE IF NOT EXISTS link_secrets (
    user_id uuid NOT NULL REFERENCES links (user_id) ON DELETE CASCADE,
    name    text NOT NULL,
    sealed  bytea NOT NULL,
    PRIMARY KEY (user_id, name)
);

-- Sign-in or link flows in progress (an upstream OAuth redirect, a
-- multi-step login), bound to the browser by `preauth_hash`, a cookie's
-- SHA-256. `state_hash` finds the attempt from a callback; `payload_sealed`
-- holds its secrets (e.g. a PKCE verifier), sealed with the attempt ID.
CREATE TABLE IF NOT EXISTS link_attempts (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    preauth_hash   bytea NOT NULL,
    state_hash     bytea UNIQUE,
    payload_sealed bytea,
    next           text,
    created_at     timestamptz NOT NULL DEFAULT now(),
    expires_at     timestamptz NOT NULL
);

-- OAuth clients, registered dynamically (RFC 7591) or resolved from a
-- Client ID Metadata Document (client_id is then the document URL).
CREATE TABLE IF NOT EXISTS oauth_clients (
    client_id                  text PRIMARY KEY,
    client_secret_hash         bytea,
    client_name                text,
    client_uri                 text,
    logo_uri                   text,
    redirect_uris              text[] NOT NULL,
    grant_types                text[] NOT NULL,
    token_endpoint_auth_method text NOT NULL DEFAULT 'none',
    source                     text NOT NULL CHECK (source IN ('dcr', 'cimd')),
    metadata                   jsonb NOT NULL DEFAULT '{}',
    created_at                 timestamptz NOT NULL DEFAULT now(),
    updated_at                 timestamptz NOT NULL DEFAULT now()
);

-- A connected agent (one per user + OAuth client) and the permissions the
-- user granted it. Revoked sessions are kept so their tool-call log survives.
-- `scope` is the service's (e.g. which workspaces it may touch).
CREATE TABLE IF NOT EXISTS agent_sessions (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id            uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    client_id          text NOT NULL REFERENCES oauth_clients (client_id) ON DELETE CASCADE,
    name               text NOT NULL,
    origin             text,
    enabled            boolean NOT NULL DEFAULT true,
    read_only          boolean NOT NULL DEFAULT false,
    allowed_tools      text[],                       -- NULL = every tool
    scope              jsonb NOT NULL DEFAULT '{}',
    use_outbox         boolean NOT NULL DEFAULT false,
    -- How long write calls wait in the outbox: a minute to a week.
    outbox_ttl_minutes integer NOT NULL DEFAULT 60
        CHECK (outbox_ttl_minutes BETWEEN 1 AND 10080),
    created_at         timestamptz NOT NULL DEFAULT now(),
    last_used_at       timestamptz,
    revoked_at         timestamptz
);
CREATE UNIQUE INDEX IF NOT EXISTS agent_sessions_active_uniq
    ON agent_sessions (user_id, client_id) WHERE revoked_at IS NULL;

-- Pending /oauth/authorize requests waiting for the user's consent.
CREATE TABLE IF NOT EXISTS oauth_requests (
    id                    uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id             text NOT NULL REFERENCES oauth_clients (client_id) ON DELETE CASCADE,
    redirect_uri          text NOT NULL,
    state                 text,
    scope                 text NOT NULL,
    resource              text,
    code_challenge        text NOT NULL,
    created_at            timestamptz NOT NULL DEFAULT now(),
    expires_at            timestamptz NOT NULL
);

-- Single-use authorization codes (hash only).
CREATE TABLE IF NOT EXISTS oauth_codes (
    code_hash        bytea PRIMARY KEY,
    client_id        text NOT NULL REFERENCES oauth_clients (client_id) ON DELETE CASCADE,
    agent_session_id uuid NOT NULL REFERENCES agent_sessions (id) ON DELETE CASCADE,
    redirect_uri     text NOT NULL,
    code_challenge   text NOT NULL,
    scope            text NOT NULL,
    resource         text,
    expires_at       timestamptz NOT NULL
);

-- Access tokens share `family_id` with the refresh token they were issued
-- with, so revoking a refresh token family also kills its access tokens.
CREATE TABLE IF NOT EXISTS oauth_access_tokens (
    token_hash       bytea PRIMARY KEY,
    agent_session_id uuid NOT NULL REFERENCES agent_sessions (id) ON DELETE CASCADE,
    family_id        uuid NOT NULL,
    scope            text NOT NULL,
    expires_at       timestamptz NOT NULL,
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS oauth_access_tokens_session_idx ON oauth_access_tokens (agent_session_id);
CREATE INDEX IF NOT EXISTS oauth_access_tokens_family_idx ON oauth_access_tokens (family_id);

-- Rotating refresh tokens. Presenting a token whose `used_at` is set revokes
-- its whole family (RFC 9700 refresh token reuse detection).
CREATE TABLE IF NOT EXISTS oauth_refresh_tokens (
    token_hash       bytea PRIMARY KEY,
    agent_session_id uuid NOT NULL REFERENCES agent_sessions (id) ON DELETE CASCADE,
    family_id        uuid NOT NULL,
    scope            text NOT NULL,
    expires_at       timestamptz NOT NULL,
    used_at          timestamptz,
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS oauth_refresh_tokens_session_idx ON oauth_refresh_tokens (agent_session_id);
CREATE INDEX IF NOT EXISTS oauth_refresh_tokens_family_idx ON oauth_refresh_tokens (family_id);

-- Every MCP tool call, with bounded and redacted arguments and results.
-- Write calls of sessions using the outbox start `queued` until the user
-- approves (then `running`), discards, or lets them expire. When the user
-- edited a call before approving it, `original_arguments` holds the agent's.
CREATE TABLE IF NOT EXISTS tool_calls (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id            uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    agent_session_id   uuid NOT NULL REFERENCES agent_sessions (id) ON DELETE CASCADE,
    tool               text NOT NULL,
    arguments          jsonb NOT NULL,
    original_arguments jsonb,
    status             text NOT NULL CONSTRAINT tool_calls_status_check CHECK (status IN
                           ('running', 'ok', 'error', 'denied', 'queued', 'discarded', 'expired')),
    result             jsonb,
    error              text,
    duration_ms        integer,
    outbox_expires_at  timestamptz,
    decided_at         timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS tool_calls_user_idx ON tool_calls (user_id, created_at DESC);
CREATE INDEX IF NOT EXISTS tool_calls_session_idx ON tool_calls (agent_session_id, created_at DESC);
CREATE INDEX IF NOT EXISTS tool_calls_outbox_idx ON tool_calls (user_id) WHERE status = 'queued';

-- Requests waiting in the outbox, so they survive restarts. `request` is
-- the call's full arguments as JSON, AES-256-GCM sealed with the call ID as
-- associated data, since it may hold file content and secrets the log leaves
-- out; it is dropped once the call is decided. `outcome` is the full result
-- of an approved call, for check_outbox. A row goes when the call's outbox
-- window closes, unless the call is still running.
CREATE TABLE IF NOT EXISTS outbox_requests (
    tool_call_id uuid PRIMARY KEY REFERENCES tool_calls (id) ON DELETE CASCADE,
    request      bytea,
    outcome      jsonb
);

-- Browsers subscribed to Web Push notifications for a user. `p256dh` and
-- `auth` are the subscription's base64url keys.
CREATE TABLE IF NOT EXISTS push_subscriptions (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    endpoint        text NOT NULL UNIQUE,
    p256dh          text NOT NULL,
    auth            text NOT NULL,
    user_agent      text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    last_success_at timestamptz
);
CREATE INDEX IF NOT EXISTS push_subscriptions_user_idx ON push_subscriptions (user_id);

-- Secrets the server generates for itself, AES-256-GCM sealed with the name
-- as associated data.
CREATE TABLE IF NOT EXISTS server_secrets (
    name       text PRIMARY KEY,
    value      bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
