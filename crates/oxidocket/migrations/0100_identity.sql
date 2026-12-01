-- Identity: addressable sessions and a cluster-wide login/signup rate limiter.

-- Sessions are keyed by token hash; give each one a stable public id so users
-- can list and revoke them without the token hash ever leaving the database.
ALTER TABLE sessions ADD COLUMN id uuid NOT NULL DEFAULT gen_random_uuid();
CREATE UNIQUE INDEX sessions_id_key ON sessions (id);

-- Every login/signup attempt is recorded *before* the credential is checked
-- (and deleted again on success), so concurrent requests on any pod count
-- against the same limit. Rows older than the window are pruned on insert.
CREATE TABLE login_attempts (
    id              bigserial PRIMARY KEY,
    kind            text NOT NULL CHECK (kind IN ('login', 'signup')),
    at              timestamptz NOT NULL DEFAULT now(),
    ip              text,
    username        text NOT NULL             -- lower-cased identifier as submitted
);
CREATE INDEX login_attempts_username_idx ON login_attempts (kind, username, at);
CREATE INDEX login_attempts_ip_idx ON login_attempts (kind, ip, at) WHERE ip IS NOT NULL;
CREATE INDEX login_attempts_at_idx ON login_attempts (at);
