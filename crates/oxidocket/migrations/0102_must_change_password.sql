-- "Must change password at next sign-in": set when an administrator hands a
-- user a password (by default for generated ones), cleared by the user's own
-- password change. While set, the account can only reach the change step.
ALTER TABLE users ADD COLUMN must_change_password boolean NOT NULL DEFAULT false;
