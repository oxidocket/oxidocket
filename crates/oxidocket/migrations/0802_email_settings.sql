-- Outgoing email (SendGrid or Amazon SES), set by administrators through
-- /api/v1/admin/email. At most one row; no row means email is not set up.

-- Versions come from a sequence, so a deleted and re-created configuration
-- never repeats an ETag a client may still hold.
CREATE SEQUENCE email_settings_version_seq;

CREATE TABLE email_settings (
    id              uuid PRIMARY KEY,
    singleton       boolean NOT NULL DEFAULT true UNIQUE CHECK (singleton),
    provider        text NOT NULL CHECK (provider IN ('sendgrid', 'ses')),
    enabled         boolean NOT NULL,
    -- Sealed by the application and bound to this row and column: an address
    -- (a shared mailbox included) and a sender name are personal data.
    from_address_ct bytea NOT NULL,
    from_name_ct    bytea,
    reply_to_ct     bytea,
    config          jsonb NOT NULL,               -- non-secret, provider-specific settings
    -- Write-only credentials, one JSON object sealed under OXIDOCKET_SECRET_KEY
    -- with the row id as associated data.
    secrets         bytea NOT NULL,
    secret_names    text[] NOT NULL,              -- which secrets are set (never the values)
    version         bigint NOT NULL DEFAULT nextval('email_settings_version_seq'),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    -- NULL when the change was not made by a user account.
    updated_by      uuid REFERENCES users (id) ON DELETE SET NULL
);
