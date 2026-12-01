-- Search: how often saved filters are run (shown in the filters list).
-- Owned by the search team (0600-0699).

ALTER TABLE saved_filters
    ADD COLUMN run_count   bigint NOT NULL DEFAULT 0,
    ADD COLUMN last_run_at timestamptz;
