-- Previews of attachments: office documents as PDF, made by the optional
-- converter (see `attachments::previews`). They belong to the content, so
-- copies of a file share one, and it goes with the last of them.

-- Also the queue: `waiting` and `converting` rows are what is to be done.
-- Whoever has a row takes no lock on its content, which comes first: the
-- deletion of the content waits for the preview.
CREATE TABLE attachment_previews (
    content_id      uuid PRIMARY KEY REFERENCES attachment_contents (id) ON DELETE CASCADE,
    state           text NOT NULL DEFAULT 'waiting'
                    CHECK (state IN ('waiting', 'converting', 'ready', 'failed')),
    reason          text CHECK (reason IN ('unreadable', 'timeout', 'out_of_memory',
                                           'result_too_large', 'unavailable')),
    -- Who asked first. People take turns.
    requested_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    requested_at    timestamptz NOT NULL DEFAULT now(),
    started_at      timestamptz,
    -- How often it was begun without an answer about it. Counted before.
    attempts        int NOT NULL DEFAULT 0,
    -- The worker that converts it, until when at most. A result counts only
    -- while the row still has the claim.
    claim           uuid,
    lease_until     timestamptz,
    -- `unavailable`: when it can be asked for again.
    retry_at        timestamptz,
    size_bytes      bigint NOT NULL DEFAULT 0,
    sha256          text NOT NULL DEFAULT '',
    truncated       boolean NOT NULL DEFAULT false,
    -- Something was left out that people would see in the document.
    incomplete      boolean NOT NULL DEFAULT false,
    -- To the day: previews nobody looks at are deleted, and made again if
    -- somebody does.
    last_used_at    timestamptz NOT NULL DEFAULT now(),
    CHECK ((state = 'failed') = (reason IS NOT NULL)),
    CHECK ((state = 'converting') = (claim IS NOT NULL AND lease_until IS NOT NULL))
);
CREATE INDEX attachment_previews_waiting_idx ON attachment_previews (requested_by, requested_at, content_id)
    WHERE state = 'waiting';
CREATE INDEX attachment_previews_converting_idx ON attachment_previews (lease_until)
    WHERE state = 'converting';
CREATE INDEX attachment_previews_turn_idx ON attachment_previews (requested_by, started_at);
CREATE INDEX attachment_previews_used_idx ON attachment_previews (last_used_at);

CREATE TABLE attachment_preview_chunks (
    content_id      uuid NOT NULL REFERENCES attachment_previews (content_id) ON DELETE CASCADE,
    seq             int NOT NULL CHECK (seq >= 0),
    data            bytea NOT NULL,
    PRIMARY KEY (content_id, seq)
);
-- Sealed bytes do not compress: do not try.
ALTER TABLE attachment_preview_chunks ALTER COLUMN data SET STORAGE EXTERNAL;
