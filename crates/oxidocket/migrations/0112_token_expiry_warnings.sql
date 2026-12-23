-- Fail rather than queue every request behind a lock on a busy table.
SET LOCAL lock_timeout = '3s';

-- Which expiries of API tokens their owner was emailed about: each (token,
-- expiry) once. A token whose expiry changes can be warned about again.
CREATE TABLE api_token_expiry_warnings (
    token_id    uuid NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    expires_at  timestamptz NOT NULL,
    warned_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (token_id, expires_at)
);

-- When each person was last sent such an email (or one was started). It limits
-- them to one a day, whatever happens to their tokens, address or jobs.
CREATE TABLE api_token_warning_emails (
    user_id     uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    sent_at     timestamptz NOT NULL
);

-- Housekeeping looks for tokens about to expire every minute.
CREATE INDEX api_tokens_expires_idx ON api_tokens (expires_at) WHERE revoked_at IS NULL;
