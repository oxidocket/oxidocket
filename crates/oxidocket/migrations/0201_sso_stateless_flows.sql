-- Login flows are now stateless (sealed browser cookie), so anonymous login
-- starts write nothing. `sso_flows` only holds one-time SAML tickets, created
-- after a verified assertion; drop the per-flow columns it no longer uses.
ALTER TABLE sso_flows
    DROP COLUMN request_id,
    DROP COLUMN nonce,
    DROP COLUMN pkce_verifier,
    DROP COLUMN return_to;
ALTER TABLE sso_flows ALTER COLUMN user_id SET NOT NULL;
COMMENT ON TABLE sso_flows IS
    'One-time SAML login tickets: state_hash = SHA-256(ticket), browser_hash = SHA-256(RelayState).';
