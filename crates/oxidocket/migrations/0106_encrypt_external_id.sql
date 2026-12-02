-- The identity-provider identity of an SSO account (users.external_id,
-- "<provider id>:<subject>") is personal data too: a SAML NameID is often the
-- person's email address and an LDAP subject a distinguished name. Same
-- expand/contract shape as 0105 (the Rust backfill after the migrations moves
-- the data, adds CHECK (external_id IS NULL) and drops users_external_key):
--
--   external_id_ct       the sealed "<provider id>:<subject>".
--   external_id_bidx     keyed blind index of that exact value.
--   external_provider_id the provider part (not personal data), so "users
--                        linked to this provider" stays a plain query.
-- Each migration runs in a transaction, so this applies to its statements
-- only: ALTER TABLE users waits at most a few seconds for its lock (and fails
-- the migrate Job, which retries) instead of queueing behind a long reader and,
-- behind it, every other query on users.
SET LOCAL lock_timeout = '3s';

ALTER TABLE users
    ADD COLUMN external_id_ct       bytea,
    ADD COLUMN external_id_bidx     bytea,
    ADD COLUMN external_provider_id uuid,
    ADD CONSTRAINT users_external_id_enc_pair CHECK ((external_id_ct IS NULL) = (external_id_bidx IS NULL));

CREATE UNIQUE INDEX users_external_bidx_key ON users (auth_source, external_id_bidx)
    WHERE external_id_bidx IS NOT NULL;
CREATE INDEX users_external_provider_idx ON users (external_provider_id)
    WHERE external_provider_id IS NOT NULL;

-- Audit entries of SSO refusals and unlinks recorded the subject as given.
-- It is rewritten to a marker for values that identify a person (an email address, a DN) (the Rust code now
-- records a keyed digest for them).
UPDATE audit_log
   SET data = jsonb_set(data, '{subject}', '"identifying"')
 WHERE action IN ('auth.sso_refused', 'user.sso_unlinked', 'user.sso_linked')
   AND jsonb_typeof(data -> 'subject') = 'string'
   AND (data ->> 'subject' LIKE '%@%' OR data ->> 'subject' LIKE '%=%');
