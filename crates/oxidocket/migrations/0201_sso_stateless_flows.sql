-- Login flows are now stateless (sealed browser cookie), so anonymous login
-- starts write nothing. `sso_flows` only holds one-time SAML tickets, created
-- after a verified assertion; drop the per-flow columns it no longer uses.
-- Logins in progress during the upgrade (rows without a user) are dropped;
-- those users simply start their login again.
DELETE FROM sso_flows WHERE user_id IS NULL;
ALTER TABLE sso_flows
    DROP COLUMN request_id,
    DROP COLUMN nonce,
    DROP COLUMN pkce_verifier,
    DROP COLUMN return_to;
ALTER TABLE sso_flows ALTER COLUMN user_id SET NOT NULL;
COMMENT ON TABLE sso_flows IS
    'One-time SAML login tickets: state_hash = SHA-256(ticket), browser_hash = SHA-256(RelayState).';
