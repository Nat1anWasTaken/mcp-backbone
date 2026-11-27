#!/usr/bin/env bash
# End-to-end smoke test of the example service: starts the built binary,
# signs in, connects an MCP client over OAuth (registration, PKCE, consent,
# token), and sends a write through the outbox.
#
# Needs DATABASE_URL (an empty, throwaway database), curl and jq, and
# `cargo build -p notes-mcp` plus `pnpm --filter notes-mcp-web build` first.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
PORT=${PORT:-18080}
URL="http://127.0.0.1:$PORT"
WORK=$(mktemp -d)
JAR="$WORK/cookies"
trap 'kill "$SERVER" 2>/dev/null || true; rm -rf "$WORK"' EXIT

fail() { echo "e2e: $*" >&2; [ -f "$WORK/server.log" ] && tail -40 "$WORK/server.log" >&2; exit 1; }
expect() { [ "$1" = "$2" ] || fail "expected $2, got $1 ($3)"; }

PUBLIC_URL=$URL BIND_ADDR=127.0.0.1:$PORT \
  ENCRYPTION_KEY=$(head -c 32 /dev/urandom | base64) \
  WEB_DIST="$ROOT/examples/notes/web/dist" RUST_LOG=warn \
  "$ROOT/target/debug/notes-mcp" >"$WORK/server.log" 2>&1 &
SERVER=$!
for _ in $(seq 50); do curl -fs "$URL/healthz" >/dev/null && break; sleep 0.2; done
curl -fs "$URL/healthz" >/dev/null || fail "the server did not start"

# Static files and discovery.
curl -fs "$URL/sessions" | grep -q '<div id="root">' || fail "SPA fallback"
curl -fs "$URL/sw.js" | grep -q showNotification || fail "service worker"
expect "$(curl -fs "$URL/api/meta" | jq -r .features.outbox)" true "meta"
expect "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/mcp")" 401 "anonymous /mcp"
curl -fs "$URL/.well-known/oauth-authorization-server" | jq -e .registration_endpoint >/dev/null || fail "metadata"

# Sign in to the dashboard.
dashboard() { curl -fs -b "$JAR" -c "$JAR" -H "Origin: $URL" -H 'Content-Type: application/json' "$@"; }
dashboard -X POST "$URL/auth/notes" -d '{"name": "Alice"}' >/dev/null || fail "sign-in"
expect "$(dashboard "$URL/api/me" | jq -r .user.name)" Alice "me"

# Connect a client: register, authorize with PKCE, consent, exchange the code.
REDIRECT=http://127.0.0.1:9/callback
VERIFIER=dBjftJeZ4CVP-mJ92K9-OInbo0-2G2SVvBNLgSsxNjk
CHALLENGE=vkRMquJVBhilqWKo7Eh-mZY-FzEJuYL95XVg6gH_Qpk
CLIENT=$(curl -fs -X POST "$URL/oauth/register" -H 'Content-Type: application/json' \
  -d "{\"client_name\": \"e2e\", \"redirect_uris\": [\"$REDIRECT\"], \"token_endpoint_auth_method\": \"none\", \"grant_types\": [\"authorization_code\", \"refresh_token\"]}" \
  | jq -r .client_id)
CONSENT=$(curl -s -o /dev/null -w '%{redirect_url}' -b "$JAR" -G "$URL/oauth/authorize" \
  --data-urlencode response_type=code --data-urlencode "client_id=$CLIENT" \
  --data-urlencode "redirect_uri=$REDIRECT" --data-urlencode "code_challenge=$CHALLENGE" \
  --data-urlencode code_challenge_method=S256 --data-urlencode state=xyz)
REQUEST=${CONSENT##*/consent/}
[ -n "$REQUEST" ] && [ "$REQUEST" != "$CONSENT" ] || fail "authorize did not ask for consent: $CONSENT"
CALLBACK=$(dashboard -X POST "$URL/api/oauth/requests/$REQUEST" \
  -d '{"approve": true, "use_outbox": true}' | jq -r .redirect_to)
CODE=$(sed -E 's/.*[?&]code=([^&]+).*/\1/' <<<"$CALLBACK")
TOKEN=$(curl -fs -X POST "$URL/oauth/token" -d grant_type=authorization_code \
  -d "code=$CODE" -d "client_id=$CLIENT" --data-urlencode "redirect_uri=$REDIRECT" \
  -d "code_verifier=$VERIFIER" | jq -r .access_token)
[ -n "$TOKEN" ] && [ "$TOKEN" != null ] || fail "no access token"

# Use the tools.
mcp() {
  curl -fs -X POST "$URL/mcp" -H "Authorization: Bearer $TOKEN" \
    -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
    -d "{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"$1\", \"params\": $2}"
}
TOOLS=$(mcp tools/list '{}' | jq -r '[.result.tools[].name] | join(",")')
expect "$TOOLS" "list_notes,write_note,delete_note,check_outbox,discard_outbox" "tools/list"
QUEUED=$(mcp tools/call '{"name": "write_note", "arguments": {"title": "Hi", "text": "draft"}}')
expect "$(jq -r .result.structuredContent.status <<<"$QUEUED")" queued "write_note"
CALL=$(jq -r .result.structuredContent.tool_call_id <<<"$QUEUED")
expect "$(dashboard -X POST "$URL/api/tool-calls/$CALL/approve" -d '{"arguments": {"text": "final"}}' | jq -r .status)" ok "approve"
mcp tools/call "{\"name\": \"check_outbox\", \"arguments\": {\"tool_call_id\": \"$CALL\"}}" \
  | jq -r '.result.content[0].text' | grep -q "edited this request" || fail "check_outbox"
expect "$(mcp tools/call '{"name": "list_notes", "arguments": {}}' | jq -r '.result.content[0].text | fromjson | .[0].text')" final "list_notes"
expect "$(dashboard "$URL/api/tool-calls" | jq '.items | length')" 2 "activity log"

echo "e2e: ok"
