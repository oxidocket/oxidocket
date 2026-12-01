-- Administration: live instance settings and indexes for the admin consoles.

-- One row (id = true) holding the settings document. Unknown keys are
-- ignored on read, so a rollback after a newer release keeps working.
CREATE TABLE instance_settings (
    id              boolean PRIMARY KEY DEFAULT true CHECK (id),
    settings        jsonb NOT NULL DEFAULT '{}'::jsonb,
    version         bigint NOT NULL DEFAULT 0,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    updated_by      uuid REFERENCES users (id) ON DELETE SET NULL
);
INSERT INTO instance_settings (id) VALUES (true);

-- Audit browser: filter by actor, newest first.
CREATE INDEX audit_log_actor_idx ON audit_log (actor_id, id DESC) WHERE actor_id IS NOT NULL;
-- Jobs console: filter and count by status and kind.
CREATE INDEX jobs_status_kind_idx ON jobs (status, kind, created_at DESC);
-- Session administration: newest first across all users.
CREATE INDEX sessions_created_idx ON sessions (created_at DESC, id DESC);
