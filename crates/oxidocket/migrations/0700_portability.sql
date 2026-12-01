-- Import/export (0700-0799). Archives live in Postgres because pods are
-- stateless and share no disk. An archive is a row plus 1 MiB bytea chunks:
-- a chunk table streams, replicates and backs up like any other data, unlike
-- large objects, which need lo_unlink bookkeeping and special pg_dump flags.
--
-- kind = 'export': a finished export, keyed by its job id, downloadable by
--        its creator until expires_at.
-- kind = 'upload': an uploaded (or Jira-converted) archive awaiting a dry run
--        and an apply; `applied_at` and `result` make the apply job idempotent.

CREATE TABLE portability_archives (
    id              uuid PRIMARY KEY,
    kind            text NOT NULL CHECK (kind IN ('export', 'upload')),
    scope           text NOT NULL CHECK (scope IN ('project', 'instance')),
    -- Where an upload came from: a native archive or a converted Jira export.
    source          text NOT NULL DEFAULT 'oxidocket'
                    CHECK (source IN ('oxidocket', 'jira_json', 'jira_csv')),
    -- Project exports: the exported projects, re-checked at download time.
    project_ids     uuid[] NOT NULL DEFAULT '{}',
    created_by      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    filename        text NOT NULL,
    size_bytes      bigint NOT NULL DEFAULT 0,
    sha256          text NOT NULL DEFAULT '',
    created_at      timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    -- Uploads: what the archive holds, found by reading it once on upload
    -- (users, projects, counts, problems). Dry runs combine it with the
    -- instance's current state without reading the archive again.
    analysis        jsonb,
    apply_job_id    uuid,
    -- The last failed apply: message and the record it failed on.
    failure         jsonb,
    applied_at      timestamptz,
    result          jsonb
);
CREATE INDEX portability_archives_expires_idx ON portability_archives (expires_at);
CREATE INDEX portability_archives_creator_idx ON portability_archives (created_by, created_at DESC);

CREATE TABLE portability_chunks (
    archive_id      uuid NOT NULL REFERENCES portability_archives (id) ON DELETE CASCADE,
    seq             int NOT NULL CHECK (seq >= 0),
    data            bytea NOT NULL,
    PRIMARY KEY (archive_id, seq)
);
