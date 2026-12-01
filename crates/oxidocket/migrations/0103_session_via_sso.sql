-- Sessions started by an SSO sign-in (LDAP, OIDC, SAML) never used the local
-- password, so "must change password" does not block them. The flag stays on
-- the account: the administrator-issued password still has to be replaced
-- before a password sign-in can do anything.
ALTER TABLE sessions ADD COLUMN via_sso boolean NOT NULL DEFAULT false;
