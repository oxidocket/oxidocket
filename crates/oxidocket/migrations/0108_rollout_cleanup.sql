-- Where the startup and hourly redaction of audit entries (users::backfill::
-- redact_new_audit_entries) got to: the highest audit_log id it has handled.
-- Each run reads only newer rows, and the first one reads the whole history,
-- so what an old pod wrote during a rolling deploy is caught however long a
-- rollback lasted.
CREATE TABLE rollout_cleanup (
    id           boolean PRIMARY KEY DEFAULT true CHECK (id),
    audit_log_id bigint NOT NULL DEFAULT 0
);
INSERT INTO rollout_cleanup DEFAULT VALUES;
