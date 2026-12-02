-- A session records where it was opened from (IP address) and with what
-- (user agent). Both identify a person, so the application seals them before
-- they reach the database (XChaCha20-Poly1305, key from OXIDOCKET_SECRET_KEY),
-- bound to the session's id so a value copied to another session does not
-- open. Expand step: the plaintext `ip` and `user_agent` columns stay until a
-- later release drops them. They are NULL for every session this release
-- creates; what the previous release (still serving during a rolling deploy)
-- writes there is sealed and cleared by the housekeeping (`users::backfill`),
-- and no CHECK guard stops it, so that older pods can keep signing people in.
--
-- Each migration runs in a transaction, so the lock timeout applies to this one
-- only: ALTER TABLE gives up after a few seconds (the migrate Job retries)
-- instead of queueing behind a long reader of `sessions`.
SET LOCAL lock_timeout = '3s';

ALTER TABLE sessions
    ADD COLUMN ip_ct         bytea,
    ADD COLUMN user_agent_ct bytea;
