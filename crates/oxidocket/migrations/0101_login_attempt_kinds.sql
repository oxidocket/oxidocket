-- Authenticated password changes get their own limiter bucket, separate from
-- anonymous logins. `username` now holds a limiter key: `user:<uuid>` for a
-- known account, `name:<identifier>` otherwise.
ALTER TABLE login_attempts DROP CONSTRAINT login_attempts_kind_check;
ALTER TABLE login_attempts ADD CONSTRAINT login_attempts_kind_check
    CHECK (kind IN ('login', 'signup', 'password'));
ALTER TABLE login_attempts RENAME COLUMN username TO key;
