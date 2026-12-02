-- Personal data is stored sealed only. The plaintext columns that the
-- encryption migrations (0105, 0106, 0002, 0109) left beside the sealed ones are
-- dropped, together with the indexes and guards that referred to them.
--
-- `username_ct` / `username_bidx` / `display_name_ct` exist for every user (the
-- application seals them when it inserts the row); the others stay optional.
SET LOCAL lock_timeout = '3s';

ALTER TABLE users
    DROP CONSTRAINT IF EXISTS users_email_plaintext_cleared,
    DROP CONSTRAINT IF EXISTS users_external_id_plaintext_cleared,
    DROP CONSTRAINT IF EXISTS users_username_sealed;

DROP INDEX IF EXISTS users_username_key;

ALTER TABLE users
    DROP COLUMN username,
    DROP COLUMN display_name,
    DROP COLUMN avatar_url,
    DROP COLUMN email,
    DROP COLUMN external_id,
    ALTER COLUMN username_ct SET NOT NULL,
    ALTER COLUMN username_bidx SET NOT NULL,
    ALTER COLUMN display_name_ct SET NOT NULL;

ALTER TABLE sessions
    DROP COLUMN ip,
    DROP COLUMN user_agent;
