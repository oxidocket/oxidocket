-- When a user's linked SSO identity last completed a login. An identity an
-- administrator linked by hand (possibly with a typo in the subject) is not
-- trusted as a way in until it has actually been used; the lock-out guards
-- only count proven identities.
ALTER TABLE users ADD COLUMN sso_proven_at timestamptz;

-- Backfill: SSO accounts that have signed in through SSO before.
UPDATE users u
   SET sso_proven_at = l.at
  FROM (SELECT actor_id, max(at) AS at FROM audit_log
         WHERE action = 'auth.login' AND data->>'method' IN ('ldap', 'oidc', 'saml')
         GROUP BY actor_id) l
 WHERE u.id = l.actor_id AND u.auth_source <> 'local';
