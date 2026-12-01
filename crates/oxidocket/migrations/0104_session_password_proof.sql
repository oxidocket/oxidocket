-- One-shot proof that a session was opened with the account's current
-- password: SHA-256 of the password hash a local sign-in verified. During a
-- forced password change it stands in for re-typing the temporary password,
-- once, and only while it still matches the current hash (an admin reset in
-- between invalidates it). NULL for every other session.
ALTER TABLE sessions ADD COLUMN proves_password bytea;
