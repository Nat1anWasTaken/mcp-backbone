INSERT INTO users (id, hackmd_user_id, user_path, name)
VALUES ('00000000-0000-0000-0000-000000000001', 'legacy-1', 'alice', 'Alice');
INSERT INTO hackmd_links (user_id, token_sealed, token_hash, status)
VALUES ('00000000-0000-0000-0000-000000000001', '\x0102', 'abc', 'needs_relink');
INSERT INTO oauth_clients (client_id, redirect_uris, grant_types, source)
VALUES ('client-1', ARRAY['https://agent.example/cb'], ARRAY['authorization_code'], 'dcr');
INSERT INTO agent_sessions (id, user_id, client_id, name, read_only, workspace_scope)
VALUES ('00000000-0000-0000-0000-0000000000a1', '00000000-0000-0000-0000-000000000001',
        'client-1', 'Claude', true, '{"mode":"allow","personal":false,"teams":[]}');
INSERT INTO tool_calls (user_id, agent_session_id, tool, arguments, status)
VALUES ('00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-0000000000a1',
        'hackmd_get_note', '{}', 'ok');
