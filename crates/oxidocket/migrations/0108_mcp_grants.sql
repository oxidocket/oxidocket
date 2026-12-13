-- MCP grants: the operations an API key may perform on the `/mcp` endpoint.
-- A separate column, not the REST scopes: grants imply nothing on REST and
-- the REST scopes imply nothing on MCP. Empty (the default, and every key
-- created before this migration) means no MCP access at all.
--
-- The values are a closed enum, enforced here as well as in the application.
-- Each migration runs in a transaction, so the lock timeout below applies to
-- this one only: the ALTER gives up after a few seconds (the migrate Job
-- retries) instead of queueing behind a long reader of `api_tokens`.
SET LOCAL lock_timeout = '3s';

ALTER TABLE api_tokens
    ADD COLUMN mcp_grants text[] NOT NULL DEFAULT '{}',
    ADD CONSTRAINT api_tokens_mcp_grants_known CHECK (
        mcp_grants <@ ARRAY['issues.search', 'issues.read', 'issues.create',
                            'issues.update', 'issues.delete', 'users.find']::text[]
    );
