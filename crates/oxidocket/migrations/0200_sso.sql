-- Single sign-on: identity providers (LDAP, OIDC, SAML), in-flight browser
-- login flows, SAML replay protection, and the local-login switch.
-- Owned by the SSO team (range 0200-0299).

CREATE TABLE auth_providers (
    id              uuid PRIMARY KEY,
    kind            text NOT NULL CHECK (kind IN ('ldap', 'oidc', 'saml')),
    name            text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    enabled         boolean NOT NULL DEFAULT true,
    position        int NOT NULL DEFAULT 0,       -- order of login buttons
    config          jsonb NOT NULL,               -- non-secret, kind-specific settings
    -- Write-only secrets (bind password, client secret, SP private key) as one
    -- JSON object sealed with XChaCha20-Poly1305 under OXIDOCKET_SECRET_KEY.
    -- The provider id is bound as associated data, so a ciphertext cannot be
    -- moved to another row.
    secrets         bytea,
    secret_names    text[] NOT NULL DEFAULT '{}', -- which secrets are set (never the values)
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX auth_providers_name_key ON auth_providers (lower(name));

-- Instance-wide login settings (a single row).
CREATE TABLE auth_settings (
    singleton           boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    local_login_enabled boolean NOT NULL DEFAULT true,
    updated_at          timestamptz NOT NULL DEFAULT now()
);
INSERT INTO auth_settings DEFAULT VALUES;

-- In-flight OIDC/SAML browser logins. Pods are stateless, so state, nonce,
-- PKCE verifier and SAML request id live here. Each row is single-use and
-- bound to the browser that started it (hash of a cookie value).
CREATE TABLE sso_flows (
    id              uuid PRIMARY KEY,
    provider_id     uuid NOT NULL REFERENCES auth_providers (id) ON DELETE CASCADE,
    state_hash      bytea NOT NULL UNIQUE,  -- SHA-256 of OIDC `state` / SAML RelayState
    browser_hash    bytea NOT NULL,         -- SHA-256 of the oxidocket_sso cookie
    request_id      text,                   -- SAML AuthnRequest ID (InResponseTo)
    nonce           text,                   -- OIDC nonce
    pkce_verifier   text,                   -- OIDC PKCE code verifier
    return_to       text NOT NULL DEFAULT '/',
    -- SAML: the ACS (a cross-site POST, which carries no SameSite=Lax cookie)
    -- replaces the flow with a one-time ticket row (state_hash = SHA-256 of
    -- the ticket) holding the authenticated user; the browser completes the
    -- login with a top-level GET that does carry the cookie.
    user_id         uuid REFERENCES users (id) ON DELETE CASCADE,
    created_at      timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL
);
CREATE INDEX sso_flows_expires_idx ON sso_flows (expires_at);

-- SAML assertion ids already consumed (replay protection), kept until the
-- assertion could no longer be accepted anyway.
CREATE TABLE saml_assertion_ids (
    provider_id     uuid NOT NULL REFERENCES auth_providers (id) ON DELETE CASCADE,
    assertion_id    text NOT NULL,
    expires_at      timestamptz NOT NULL,
    PRIMARY KEY (provider_id, assertion_id)
);
CREATE INDEX saml_assertion_ids_expires_idx ON saml_assertion_ids (expires_at);

-- Audit lookups for LDAP login rate limiting (recent failures per username).
CREATE INDEX audit_log_login_failed_idx ON audit_log (target_id, at DESC)
    WHERE action = 'auth.login_failed';
