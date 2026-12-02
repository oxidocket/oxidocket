-- A person's names are personal data and are encrypted by the application
-- before they reach the database (XChaCha20-Poly1305, key from
-- OXIDOCKET_SECRET_KEY), like email addresses (0105). Expand step; the data
-- move runs in Rust right after the migrations (`users::backfill`):
--
--   username_ct / username_bidx  the sealed username and a keyed blind index of
--                                its lower-cased form: uniqueness, login by
--                                username, /users/{username}, exact @mentions.
--   display_name_ct              the sealed display name.
--   avatar_url_ct                the sealed avatar URL.
--
-- The plaintext `username` and `display_name` columns stay (NOT NULL, and read
-- by the previous release, which is still serving during a rolling deploy)
-- but hold placeholders once the real values are sealed: the user's id and
-- '(encrypted)'. `avatar_url` is nullable and is cleared. A later release
-- drops all three plaintext columns and `users_username_key` (contract).
-- What an older pod writes into them meanwhile is sealed and replaced by the
-- housekeeping (no CHECK guard: it would make the older pods' signups fail).
--
-- Each migration runs in a transaction, so the lock timeout applies to this one
-- only: ALTER TABLE users waits at most a few seconds for its lock (and fails
-- the migrate Job, which retries) instead of queueing behind a long reader and,
-- behind it, every other query on users.
SET LOCAL lock_timeout = '3s';

ALTER TABLE users
    ADD COLUMN username_ct     bytea,
    ADD COLUMN username_bidx   bytea,
    ADD COLUMN display_name_ct bytea,
    ADD COLUMN avatar_url_ct   bytea,
    ADD CONSTRAINT users_username_enc_pair CHECK ((username_ct IS NULL) = (username_bidx IS NULL));

-- All rows are NULL here, so the build is immediate.
CREATE UNIQUE INDEX users_username_bidx_key ON users (username_bidx) WHERE username_bidx IS NOT NULL;
