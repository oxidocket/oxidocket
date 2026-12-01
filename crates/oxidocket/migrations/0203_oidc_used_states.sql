-- OIDC `state` values that already completed a login. Recorded after a
-- successful token exchange, so a replayed callback fails locally even if
-- the identity provider accepts an authorization code twice. Kept until the
-- flow cookie that carried the state has expired anyway.
CREATE TABLE oidc_used_states (
    state_hash      bytea PRIMARY KEY,     -- SHA-256 of the state
    expires_at      timestamptz NOT NULL
);
CREATE INDEX oidc_used_states_expires_idx ON oidc_used_states (expires_at);
