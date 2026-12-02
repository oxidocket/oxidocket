-- Email addresses are personal data: the application encrypts them before
-- they reach the database (XChaCha20-Poly1305, key from OXIDOCKET_SECRET_KEY).
-- Expand step. SQL cannot encrypt (the key lives in the application), so the
-- data move happens in Rust right after the migrations (`users::backfill`):
--
--   email_ct    the sealed address; opens only for its own row (the user id is
--               bound into the ciphertext) and its own column.
--   email_bidx  keyed blind index (HMAC-SHA-256 of the normalised address):
--               exact lookups and uniqueness without the plaintext.
--
-- The plaintext `email` column and the old `users_email_key` index stay until
-- the backfill has run (rolling deploys: old pods still read and write them);
-- the backfill then adds `CHECK (email IS NULL)` and drops the old index. The
-- column itself is dropped in a later release (contract).
-- Each migration runs in a transaction, so this applies to its statements
-- only: ALTER TABLE users waits at most a few seconds for its lock (and fails
-- the migrate Job, which retries) instead of queueing behind a long reader and,
-- behind it, every other query on users.
SET LOCAL lock_timeout = '3s';

ALTER TABLE users
    ADD COLUMN email_ct   bytea,
    ADD COLUMN email_bidx bytea,
    ADD CONSTRAINT users_email_enc_pair CHECK ((email_ct IS NULL) = (email_bidx IS NULL));

CREATE UNIQUE INDEX users_email_bidx_key ON users (email_bidx) WHERE email_bidx IS NOT NULL;

-- Audit entries no longer record the address a profile edit set (only that it
-- changed); redact the ones written before.
UPDATE audit_log
   SET data = jsonb_set(data, '{changes,email}', '"changed"')
 WHERE jsonb_typeof(data -> 'changes') = 'object'
   AND data -> 'changes' ? 'email';

-- Failed logins were counted under `name:<identifier>`; for an address that
-- was the address itself. They are 15-minute throttling counters: drop the
-- ones that hold an address (new ones use a keyed digest).
DELETE FROM login_attempts WHERE key LIKE 'name:%@%';
