-- Tools that change at run time, per-tool actions, and several links per user.

-- Which tools a session may call and how: actions per tool and per class of
-- tool. NULL keeps the session on `allowed_tools` and `use_outbox`.
ALTER TABLE agent_sessions ADD COLUMN IF NOT EXISTS tool_policy jsonb;

-- The hash of the tool's definition a call was made with, so a call queued
-- under a definition that has since changed is noticed.
ALTER TABLE tool_calls ADD COLUMN IF NOT EXISTS tool_hash text;

-- The tool as the dashboard described it when the call was queued, so the
-- outbox can show and edit the call against what the agent saw.
ALTER TABLE outbox_requests ADD COLUMN IF NOT EXISTS tool jsonb;

-- Links are keyed per user: '' is a service's only link, other keys name
-- one of several linked accounts (e.g. a workspace ID). Secrets of key ''
-- stay sealed with the user ID as associated data; secrets of other keys
-- are sealed with the user ID and the key.
ALTER TABLE links ADD COLUMN IF NOT EXISTS key text NOT NULL DEFAULT '';
ALTER TABLE link_secrets ADD COLUMN IF NOT EXISTS key text NOT NULL DEFAULT '';
ALTER TABLE link_secrets DROP CONSTRAINT IF EXISTS link_secrets_user_id_fkey;
ALTER TABLE link_secrets DROP CONSTRAINT IF EXISTS link_secrets_pkey;
ALTER TABLE links DROP CONSTRAINT IF EXISTS links_pkey;
ALTER TABLE links ADD CONSTRAINT links_pkey PRIMARY KEY (user_id, key);
ALTER TABLE link_secrets ADD CONSTRAINT link_secrets_pkey PRIMARY KEY (user_id, key, name);
ALTER TABLE link_secrets ADD CONSTRAINT link_secrets_link_fkey
    FOREIGN KEY (user_id, key) REFERENCES links (user_id, key) ON DELETE CASCADE;
