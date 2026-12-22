-- Invitations by email. An administrator creates one; whoever has the emailed
-- link creates their own account with it, once.
CREATE TABLE invitations (
    id               uuid PRIMARY KEY,
    -- Sealed by the application; the index is the one of users.email_bidx, so
    -- the two can be compared.
    email_ct         bytea NOT NULL,
    email_bidx       bytea NOT NULL,
    -- Each send has its own token, derived from the instance key, the id and
    -- this number. Only its SHA-256 is stored.
    generation       int NOT NULL DEFAULT 1,
    token_hash       bytea NOT NULL UNIQUE,
    -- The job of the latest send: how delivery went is read from it.
    send_job_id      uuid REFERENCES jobs (id) ON DELETE SET NULL,
    -- NULL when the master admin API key invited.
    invited_by       uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    expires_at       timestamptz NOT NULL,
    revoked_at       timestamptz,
    accepted_at      timestamptz,
    accepted_user_id uuid REFERENCES users (id) ON DELETE SET NULL,
    CHECK (revoked_at IS NULL OR accepted_at IS NULL)
);
CREATE INDEX invitations_created_idx ON invitations (created_at DESC, id DESC);
CREATE INDEX invitations_email_idx ON invitations (email_bidx);
-- For ON DELETE SET NULL when old jobs are deleted.
CREATE INDEX invitations_send_job_idx ON invitations (send_job_id);
-- An address has at most one open invitation. Expiry cannot be part of it
-- (it depends on the clock), so a new invitation revokes an expired one.
CREATE UNIQUE INDEX invitations_open_email_key ON invitations (email_bidx)
    WHERE accepted_at IS NULL AND revoked_at IS NULL;

-- Accepting has its own limiter bucket (see api::auth::limiter).
ALTER TABLE login_attempts DROP CONSTRAINT login_attempts_kind_check;
ALTER TABLE login_attempts ADD CONSTRAINT login_attempts_kind_check
    CHECK (kind IN ('login', 'signup', 'password', 'invitation'));
