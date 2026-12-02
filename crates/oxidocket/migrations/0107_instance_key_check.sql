-- A check value for OXIDOCKET_SECRET_KEY: a MAC of nothing under a key derived
-- for this purpose, recorded the first time an instance starts. A later start
-- with a different (but valid) key is refused instead of quietly failing to
-- read the encrypted data and writing new data under a second key.
CREATE TABLE instance_key_check (
    id         boolean PRIMARY KEY DEFAULT true CHECK (id),
    value      bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
