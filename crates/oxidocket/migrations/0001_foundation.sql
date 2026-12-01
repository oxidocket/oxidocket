-- Foundation schema: identity, sessions, tokens, projects + membership,
-- audit log, and the background job queue. Owned by the foundation; feature
-- migrations live in their allocated number ranges (see docs/ARCHITECTURE.md).

CREATE TABLE users (
    id              uuid PRIMARY KEY,
    username        text NOT NULL,
    email           text,
    display_name    text NOT NULL,
    password_hash   text,                     -- NULL for SSO-only accounts
    auth_source     text NOT NULL DEFAULT 'local'
                    CHECK (auth_source IN ('local', 'ldap', 'saml', 'oidc')),
    external_id     text,                     -- subject/DN at the identity provider
    is_admin        boolean NOT NULL DEFAULT false,
    is_active       boolean NOT NULL DEFAULT true,
    avatar_url      text,
    preferences     jsonb NOT NULL DEFAULT '{}'::jsonb,  -- e.g. {"theme": "dark"}
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    last_login_at   timestamptz
);
CREATE UNIQUE INDEX users_username_key ON users (lower(username));
CREATE UNIQUE INDEX users_email_key ON users (lower(email)) WHERE email IS NOT NULL;
CREATE UNIQUE INDEX users_external_key ON users (auth_source, external_id) WHERE external_id IS NOT NULL;

-- Browser sessions. Only the SHA-256 of the opaque token is stored.
CREATE TABLE sessions (
    token_hash      bytea PRIMARY KEY,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at      timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    last_seen_at    timestamptz NOT NULL DEFAULT now(),
    user_agent      text,
    ip              text
);
CREATE INDEX sessions_user_idx ON sessions (user_id);
CREATE INDEX sessions_expires_idx ON sessions (expires_at);

-- Personal access tokens for the API ("odk_..."). Hash-only storage.
CREATE TABLE api_tokens (
    id              uuid PRIMARY KEY,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name            text NOT NULL,
    token_hash      bytea NOT NULL UNIQUE,
    token_prefix    text NOT NULL,            -- first chars, for display only
    scopes          text[] NOT NULL DEFAULT '{}',
    created_at      timestamptz NOT NULL DEFAULT now(),
    last_used_at    timestamptz,
    expires_at      timestamptz,
    revoked_at      timestamptz
);
CREATE INDEX api_tokens_user_idx ON api_tokens (user_id);

CREATE TABLE projects (
    id              uuid PRIMARY KEY,
    key             text NOT NULL CHECK (key ~ '^[A-Z][A-Z0-9]{1,9}$'),
    name            text NOT NULL,
    description     text NOT NULL DEFAULT '',
    lead_id         uuid REFERENCES users (id) ON DELETE SET NULL,
    -- private: members only; internal: every signed-in user may view
    visibility      text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'internal')),
    color           text,
    icon            text,
    is_archived     boolean NOT NULL DEFAULT false,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX projects_key_key ON projects (key);

CREATE TABLE project_members (
    project_id      uuid NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role            text NOT NULL CHECK (role IN ('viewer', 'member', 'admin')),
    added_at        timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, user_id)
);
CREATE INDEX project_members_user_idx ON project_members (user_id);

-- Append-only audit trail. Written via `audit::record` in the same transaction
-- as the change it describes.
CREATE TABLE audit_log (
    id              bigserial PRIMARY KEY,
    at              timestamptz NOT NULL DEFAULT now(),
    actor_id        uuid REFERENCES users (id) ON DELETE SET NULL,
    action          text NOT NULL,            -- e.g. "project.create"
    target_type     text NOT NULL,
    target_id       text NOT NULL,
    project_id      uuid REFERENCES projects (id) ON DELETE CASCADE,
    data            jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX audit_log_at_idx ON audit_log (at DESC);
CREATE INDEX audit_log_project_idx ON audit_log (project_id, at DESC);
CREATE INDEX audit_log_target_idx ON audit_log (target_type, target_id);

-- Durable background jobs, claimed with FOR UPDATE SKIP LOCKED so any number
-- of pods can run workers safely.
CREATE TABLE jobs (
    id              uuid PRIMARY KEY,
    kind            text NOT NULL,
    payload         jsonb NOT NULL DEFAULT '{}'::jsonb,
    status          text NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    progress        real NOT NULL DEFAULT 0,  -- 0..1, for UI progress bars
    attempts        int NOT NULL DEFAULT 0,
    max_attempts    int NOT NULL DEFAULT 3,
    run_at          timestamptz NOT NULL DEFAULT now(),
    locked_by       text,
    locked_until    timestamptz,
    last_error      text,
    result          jsonb,
    created_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    finished_at     timestamptz
);
CREATE INDEX jobs_claim_idx ON jobs (run_at) WHERE status = 'queued';
CREATE INDEX jobs_created_by_idx ON jobs (created_by, created_at DESC);
